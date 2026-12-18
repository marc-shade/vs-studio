//! Controls a Roland VS-1680 from the command line.
//!
//! Uses the window's connection when VS Studio runs, and its own otherwise.
//!
//! Ends with 0 when the recorder confirmed the change, with 3 when the command
//! was sent and the recorder has no way to confirm it, and with 1 otherwise.

use clap::{Parser, Subcommand, ValueEnum};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use vs_engine::{Command, Link as Status, Motion, Record, State, Value};
use vs_link::{Client, Desk, Link, LinkError, Options, RouteFiles, Target, ports};
use vs_proto::{
    Algorithm, InsertPart, Mmc, Param, Routes, Strip, TrackStatus, Unit, UnitParam, level_db, meter_db,
};

/// Time for a command to be carried out and read back.
const CONFIRM: Duration = Duration::from_secs(6);
/// The same for all 416 routing switches.
const RESTORE: Duration = Duration::from_secs(40);
/// Exit code for a command that the recorder cannot confirm.
const UNCONFIRMED: u8 = 3;

#[derive(Parser)]
#[command(version, about = "Control a Roland VS-1680 over MIDI")]
struct Args {
    /// MIDI interface to use, by part of its name. Without it, every interface is asked.
    #[arg(long, global = true)]
    port: Option<String>,
    /// Print the recorder's state as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the MIDI interfaces.
    Ports,
    /// Show the recorder, the song and every strip, or everything about one strip.
    Status { strip: Option<Strip> },
    /// Print a line whenever something changes, until interrupted.
    Watch,
    /// Read every mixer value again.
    Read,
    /// Change a strip: `set t3 level 100`, `set i2 fx1-switch post`.
    ///
    /// Strips are t1 to t16 and i1 to i10. `status t1` lists the settings and
    /// how their values are written.
    Set {
        strip: Strip,
        param: Param,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Arm a track for recording.
    Arm { track: Strip },
    /// Set a track to play.
    Play { track: Strip },
    /// Mute a track.
    Mute { track: Strip },
    /// Let a track pass its source.
    Source { track: Strip },
    /// Run the transport.
    Transport {
        action: Motor,
        /// Needed for `record`: it overwrites the armed tracks.
        #[arg(long)]
        yes: bool,
    },
    /// Go to locator 1 to 8.
    Recall {
        #[arg(value_parser = clap::value_parser!(u8).range(1..=8))]
        locator: u8,
    },
    /// Switch the recorder's meter messages.
    Meters { state: Switch },
    /// Save and restore which strip feeds which bus.
    ///
    /// Single switches are settings of a strip: `set t5 bus3 on`.
    #[command(subcommand)]
    Routes(RouteAction),
    /// Show or change an effect unit: `fx 1`, `fx 1 set "Reverb: Effect Level" 40`.
    Fx {
        /// 1 to 4.
        unit: Unit,
        #[command(subcommand)]
        action: Option<FxAction>,
    },
    /// List the effects that can be loaded, or the fields of one.
    Effects { number: Option<u8> },
}

#[derive(Subcommand)]
enum FxAction {
    /// Change one field, by its name in `fx 1`.
    Set {
        field: String,
        #[arg(allow_hyphen_values = true)]
        value: i16,
    },
    /// Set the level at which it returns to the mix.
    Return {
        #[arg(value_parser = clap::value_parser!(u8).range(0..=127))]
        level: u8,
    },
    /// Insert it into the master, or take it out.
    Insert { state: Switch },
    /// Set the level into the master insert, in dB.
    InsertSend {
        #[arg(allow_hyphen_values = true)]
        db: String,
    },
    /// Set the level out of the master insert, in dB.
    InsertReturn {
        #[arg(allow_hyphen_values = true)]
        db: String,
    },
    /// Load another effect, by its number in `effects`.
    Algorithm {
        number: u8,
        /// Needed, because this replaces all fields.
        #[arg(long)]
        yes: bool,
    },
    /// Load a patch: 0 to 209 are the recorder's own, 300 to 499 the user's.
    Patch {
        number: u16,
        /// Needed, because this replaces all fields.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum RouteAction {
    /// List the saved routings.
    List,
    /// Save the recorder's routing. An older one of this name is kept as NAME.bak.
    Save { name: String },
    /// Replace the recorder's routing by a saved one.
    ///
    /// Reads each row of switches back before it writes the next one. The
    /// routing from before is saved as "Before restore 1", 2 and so on.
    Restore {
        /// A saved name, or the path of a file from the Atari with a / in it.
        name: String,
        /// Needed, because this replaces all 416 switches.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Motor {
    Play,
    Stop,
    Rewind,
    Forward,
    Zero,
    Record,
    /// Punch out.
    Out,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Switch {
    On,
    Off,
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(note)) => {
            eprintln!("vsctl: {note}");
            UNCONFIRMED.into()
        }
        Err(why) => {
            eprintln!("vsctl: {why}");
            ExitCode::FAILURE
        }
    }
}

struct Session {
    desk: Box<dyn Desk>,
    changes: mpsc::Receiver<()>,
}

impl Session {
    fn open(port: Option<String>) -> Result<Self, String> {
        let text = |e: LinkError| e.to_string();
        let (wake, changes) = mpsc::channel();
        // The receiver is dropped only when the program ends.
        let waker = {
            let wake = wake.clone();
            move || _ = wake.send(())
        };
        if let Some(client) = Client::connect(None, Some(Box::new(waker))).map_err(text)? {
            return Ok(Self { desk: Box::new(client), changes });
        }
        let link = Link::start(Options {
            target: port.map_or(Target::Auto, Target::Named),
            runtime_dir: None,
            on_change: Some(Box::new(move || _ = wake.send(()))),
        })
        .map_err(text)?;
        Ok(Self { desk: Box::new(link), changes })
    }

    /// Waits for a state that passes the check and returns it.
    fn until(&self, limit: Duration, check: impl Fn(&State) -> bool) -> Result<Arc<State>, Arc<State>> {
        let end = Instant::now() + limit;
        loop {
            let state = self.desk.state();
            if check(&state) {
                return Ok(state);
            }
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                return Err(state);
            };
            // A timeout ends the loop above.
            let _ = self.changes.recv_timeout(left);
        }
    }

    /// Waits until the recorder answers and the wanted settings are known.
    fn online(&self, wanted: impl Fn(Strip, Param) -> bool) -> Result<Arc<State>, String> {
        let missing = |s: &State| {
            Strip::all().flat_map(|strip| Param::ALL.map(|p| (strip, p))).find(|(strip, p)| {
                strip.address(*p).is_some() && wanted(*strip, *p) && s.strip(*strip)[*p] == Value::Unknown
            })
        };
        self.until(Duration::from_secs(15), |s| {
            s.link == Status::Online && s.motion != Motion::Unknown && missing(s).is_none()
        })
        .map_err(|s| match missing(&s) {
            Some((strip, param)) if s.link == Status::Online => {
                format!("The recorder did not report {param} of {strip}.")
            }
            _ => s.notice.clone(),
        })
    }

    /// Sends a command and waits until the recorder shows its result.
    fn confirm(&self, command: Command, done: impl Fn(&State) -> bool) -> Result<Arc<State>, String> {
        self.confirm_in(CONFIRM, command, done)
    }

    fn confirm_in(
        &self,
        limit: Duration,
        command: Command,
        done: impl Fn(&State) -> bool,
    ) -> Result<Arc<State>, String> {
        let number = self.desk.send(command).map_err(|e| e.to_string())?;
        // An older state may look like the result.
        self.until(limit, |s| s.commands >= number && done(s))
            .map_err(|s| format!("Sent, but not confirmed. {}", s.notice))
    }
}

/// Returns a note when the recorder cannot confirm what was sent.
fn run(args: Args) -> Result<Option<&'static str>, String> {
    let mut out = io::stdout().lock();
    let print = |out: &mut io::StdoutLock, text: String| match writeln!(out, "{text}") {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(String::new()),
        other => other.map_err(|e| e.to_string()),
    };
    if let Action::Ports = args.action {
        for port in ports().map_err(|e| e.to_string())? {
            print(&mut out, port.name)?;
        }
        return Ok(None);
    }
    if let Action::Effects { number } = args.action {
        print(&mut out, effects(number)?)?;
        return Ok(None);
    }
    let mut restore = None;
    if let Action::Routes(action) = &args.action {
        let files = RouteFiles::open()?;
        match action {
            RouteAction::List => {
                for name in files.names()? {
                    print(&mut out, name)?;
                }
                return Ok(None);
            }
            RouteAction::Save { .. } => {}
            RouteAction::Restore { name, yes } => {
                let routes =
                    if name.contains('/') { RouteFiles::read(name.as_ref())? } else { files.load(name)? };
                if !yes {
                    return Err("This replaces the recorder's routing. Add --yes to go ahead.".into());
                }
                restore = Some(routes);
            }
        }
    }
    let session = Session::open(args.port)?;
    if let Action::Watch = args.action {
        let mut last = String::new();
        loop {
            let state = session.desk.state();
            let line = if args.json { json(&state)? } else { summary(&state) };
            if line != last {
                print(&mut out, line.clone())?;
                last = line;
            }
            session.changes.recv().map_err(|e| e.to_string())?;
        }
    }
    if let Action::Transport { action, yes } = args.action {
        // This must work while some mixer value is not known.
        let (state, note) = match action {
            Motor::Record => record(&session, yes)?,
            _ => transport(&session, action)?,
        };
        print(&mut out, if args.json { json(&state)? } else { report(&state) })?;
        return Ok(note);
    }
    let state = session.online(|strip, param| match &args.action {
        Action::Status { strip: Some(one) } => strip == *one,
        Action::Set { strip: one, param: setting, .. } => {
            strip == *one && (param == *setting || param == Param::Link)
        }
        Action::Status { .. } if args.json => true,
        Action::Routes(_) => matches!(param, Param::Route(_)),
        Action::Fx { .. } => false,
        _ => Param::DESK.contains(&param),
    })?;
    let status = |track: Strip, status| match track {
        Strip::Track(n) => {
            let command = Command::Track { track: n, status };
            session.confirm(command, |s| match s.strip(track)[Param::Status] {
                Value::Reported(v) => TrackStatus::from_register(v) == Some(status),
                _ => false,
            })
        }
        Strip::Input(_) => Err("Only tracks have this; inputs do not.".into()),
    };
    let mut note = None;
    let state = match args.action {
        Action::Ports | Action::Watch | Action::Transport { .. } | Action::Effects { .. } => {
            unreachable!("handled above")
        }
        Action::Fx { unit, action } => {
            let (state, note) = effect(&session, unit, action)?;
            let text = if args.json { json(&state)? } else { unit_settings(&state, unit) };
            print(&mut out, text)?;
            return Ok(note);
        }
        Action::Status { strip: Some(strip) } if !args.json => {
            print(&mut out, settings(&state, strip))?;
            return Ok(None);
        }
        Action::Status { .. } => state,
        Action::Read => {
            session.confirm(Command::ReadMixer, |s| !s.reading)?;
            session.online(|_, _| true)?
        }
        Action::Set { strip, param, value } => {
            let value = param.parse_value(&value)?;
            let state = session.confirm(Command::Set { strip, param, value }, |s| {
                s.strip(strip)[param] == Value::Reported(value)
            })?;
            if !args.json && !Param::DESK.contains(&param) {
                print(&mut out, settings(&state, strip))?;
                return Ok(None);
            }
            state
        }
        Action::Arm { track } => status(track, TrackStatus::Arm)?,
        Action::Play { track } => status(track, TrackStatus::Play)?,
        Action::Mute { track } => status(track, TrackStatus::Mute)?,
        Action::Source { track } => status(track, TrackStatus::Source)?,
        Action::Recall { locator } => {
            let command = Command::Transport { action: Mmc::Recall(locator - 1), confirmed: false };
            session.desk.send(command).map_err(|e| e.to_string())?;
            note = Some("The recorder does not confirm this. Above is where it is now.");
            std::thread::sleep(Duration::from_secs(1));
            session.desk.state()
        }
        Action::Routes(action) => {
            let files = RouteFiles::open()?;
            let now = session.until(CONFIRM, |s| s.routes().is_some());
            let now = now.map_err(|s| format!("The recorder did not report its routing. {}", s.notice))?;
            let routes = now.routes().expect("just checked");
            let text = match (action, restore) {
                (RouteAction::Save { name }, _) => {
                    format!("Saved as {}", files.save(&name, &routes, now.device)?.display())
                }
                (_, Some(wanted)) => {
                    session.until(CONFIRM, State::at_rest).map_err(|_| "Stop the recorder first.")?;
                    let before = files.save_before_restore(&routes, now.device)?;
                    restore_routes(&session, wanted, &before)?;
                    "The recorder confirmed all 416 switches.".into()
                }
                _ => unreachable!("handled above"),
            };
            print(&mut out, text)?;
            return Ok(None);
        }
        Action::Meters { state } => {
            let on = state == Switch::On;
            session.confirm(Command::Meters { on }, |s| s.meters_on == Value::Reported(on.into()))?
        }
    };
    print(&mut out, if args.json { json(&state)? } else { report(&state) })?;
    Ok(note)
}

fn restore_routes(session: &Session, routes: Routes, before: &str) -> Result<(), String> {
    let ended = |s: &State| s.restoring.is_none();
    let state = session.confirm_in(RESTORE, Command::RestoreRoutes { routes }, ended)?;
    if state.routes() == Some(routes) {
        return Ok(());
    }
    Err(format!(
        "The routing may be restored only in part. {} The one from before is saved as \"{before}\".",
        state.notice
    ))
}

fn effect(session: &Session, unit: Unit, action: Option<FxAction>) -> Result<Outcome, String> {
    let known = |s: &State| {
        let effect = s.effect(unit);
        effect.silent
            || effect.algorithm.is_some() && UnitParam::ALL.iter().all(|p| effect[*p] != Value::Unknown)
    };
    let state = session.until(CONFIRM, known).map_err(|_| format!("The recorder did not report {unit}."))?;
    let Some(action) = action else {
        return Ok((state, None));
    };
    let set = |param, value| {
        let done = move |s: &State| s.effect(unit)[param] == Value::Reported(value);
        session.confirm(Command::SetUnit { unit, param, value }, done)
    };
    let db = |text: &str| Param::Insert(unit, InsertPart::Send).parse_value(text);
    let state = match action {
        FxAction::Return { level } => set(UnitParam::Return, level)?,
        FxAction::Insert { state } => set(UnitParam::Insert, u8::from(state == Switch::On))?,
        FxAction::InsertSend { db: text } => set(UnitParam::InsertSend, db(&text)?)?,
        FxAction::InsertReturn { db: text } => set(UnitParam::InsertReturn, db(&text)?)?,
        FxAction::Set { field, value } => {
            let silent = || format!("{unit} does not answer.");
            let number = state.effect(unit).algorithm.ok_or_else(silent)?;
            let algorithm = Algorithm::get(number).ok_or_else(|| format!("Effect {number} is not known."))?;
            let at = algorithm.fields.iter().position(|f| f.name.eq_ignore_ascii_case(&field));
            let at = at.ok_or_else(|| {
                format!(
                    "{unit} runs {}, which has no field \"{field}\". `fx {}` lists them.",
                    algorithm.name,
                    unit as u8 + 1
                )
            })?;
            let field = &algorithm.fields[at];
            if !field.contains(value) {
                return Err(format!("{} goes from {} to {}.", field.name, field.low, field.high));
            }
            let command = Command::Effect { unit, algorithm: algorithm.number, field: at as u8, value };
            session.confirm(command, |s| {
                let effect = s.effect(unit);
                effect.algorithm == Some(number) && effect.values.get(at) == Some(&Value::Reported(value))
            })?
        }
        FxAction::Algorithm { yes: false, .. } | FxAction::Patch { yes: false, .. } => {
            return Err(format!("This replaces all settings of {unit}. Add --yes to go ahead."));
        }
        FxAction::Algorithm { number, .. } => {
            let command = Command::Algorithm { unit, number, confirmed: true };
            session.confirm(command, |s| s.effect(unit).algorithm == Some(number.into()))?
        }
        FxAction::Patch { number, .. } => {
            let command = Command::Patch { unit, number, confirmed: true };
            let state = session.confirm(command, |s| s.effect(unit).algorithm.is_some())?;
            let note = "The recorder does not say which patch it loaded. Above is what the unit has now.";
            return Ok((state, Some(note)));
        }
    };
    Ok((state, None))
}

fn effects(number: Option<u8>) -> Result<String, String> {
    let Some(number) = number else {
        let lines: Vec<_> = Algorithm::all().iter().map(|a| format!("{:<3} {}", a.number, a.name)).collect();
        return Ok(lines.join("\n"));
    };
    let algorithm = Algorithm::get(number.into()).ok_or("The effects are numbered 0 to 35.")?;
    let lines = algorithm.fields.iter().map(|f| format!("{:<40} {} to {}", f.name, f.low, f.high));
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

/// The state after a command, and why that is no proof of its effect.
type Outcome = (Arc<State>, Option<&'static str>);

fn record(session: &Session, yes: bool) -> Result<Outcome, String> {
    ready(session, |s| s.link == Status::Online)?;
    let state = session.confirm(Command::ReadTracks, |s| s.tracks_checked)?;
    let tracks = state.armed();
    let names: Vec<_> =
        (0..16).filter(|i| tracks & 1 << i != 0).map(|i| Strip::Track(i).to_string()).collect();
    if !names.is_empty() && !yes {
        return Err(format!("This overwrites {}. Add --yes to go ahead.", names.join(", ")));
    }
    let runs = |s: &State| s.motion == Motion::Playing && s.motion_reported && s.record == Record::Sent;
    let state = session.confirm(Command::Record { tracks }, runs)?;
    Ok((state, Some("The recorder does not report recording. Check that REC is lit on it.")))
}

fn transport(session: &Session, action: Motor) -> Result<Outcome, String> {
    let (action, motion) = match action {
        Motor::Play => (Mmc::Play, Motion::Playing),
        Motor::Stop => (Mmc::Stop, Motion::Stopped),
        Motor::Rewind => (Mmc::Rewind, Motion::Shuttling),
        Motor::Forward => (Mmc::Forward, Motion::Shuttling),
        Motor::Zero => (Mmc::LocateZero, Motion::Stopped),
        Motor::Record => unreachable!("has its own function"),
        Motor::Out => (Mmc::PunchOut, Motion::Playing),
    };
    let zero = |s: &State| {
        s.position.is_some_and(|p| p.blocks == 0)
            || s.timecode.is_some_and(|t| [t.hours, t.minutes, t.seconds, t.frames] == [0; 4])
    };
    // Stop is accepted as soon as the recorder is known, everything else once
    // it answers.
    let known = |s: &State| s.link == Status::Online || action == Mmc::Stop && s.takes_stop();
    ready(session, known)?;
    let state = session.confirm(Command::Transport { action, confirmed: false }, |s| {
        s.motion == motion && s.motion_reported && (action != Mmc::LocateZero || zero(s))
    })?;
    let recording = matches!(action, Mmc::Play | Mmc::PunchOut) && state.record != Record::Off;
    let note = (recording || action == Mmc::PunchOut).then_some(
        "The recorder runs. Whether it still records shows only on the recorder: check that REC is off.",
    );
    Ok((state, note))
}

fn ready(session: &Session, check: impl Fn(&State) -> bool) -> Result<(), String> {
    session.until(Duration::from_secs(15), check).map(drop).map_err(|s| s.notice.clone())
}

fn json(state: &State) -> Result<String, String> {
    serde_json::to_string(state).map_err(|e| e.to_string())
}

fn motion_name(state: &State) -> &'static str {
    match state.motion {
        _ if state.record == Record::Sent => "record sent",
        Motion::Playing if state.record == Record::Pressed => "recording",
        Motion::Unknown => "in an unknown state",
        Motion::Stopped => "stopped",
        Motion::Playing => "playing",
        Motion::Shuttling => "winding",
    }
}

fn time(state: &State) -> String {
    match (state.position, state.timecode) {
        (Some(position), _) => {
            let ms = (position.seconds() * 1000.0) as u64;
            format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
        }
        (None, Some(timecode)) => timecode.to_string(),
        (None, None) => "--:--:--".into(),
    }
}

fn summary(state: &State) -> String {
    let song = state.song.as_deref().unwrap_or("--");
    format!("{}  {}  {song}  {}", time(state), motion_name(state), state.notice)
}

fn shown<T: std::fmt::Display>(value: Value<T>) -> String {
    match value {
        Value::Unknown => "--".into(),
        Value::Sent(v) => format!("{v}?"),
        Value::Reported(v) => v.to_string(),
    }
}

/// Everything about one strip: the name, the value, and what it means.
fn settings(state: &State, strip: Strip) -> String {
    let mut text = format!("{}\n\n{strip}", summary(state));
    for param in Param::ALL.into_iter().filter(|p| strip.address(*p).is_some()) {
        let leader = state.leader(strip).filter(|_| param.is_shared()).unwrap_or(strip);
        let value = state.strip(leader)[param];
        let mut meaning =
            value.get().map(|v| param.text(v)).filter(|t| *t != shown(value)).unwrap_or_default();
        if param.is_mid_band() && state.eq_mode == Value::Reported(0) {
            meaning = "not used, the EQ has 2 bands".into();
        } else if leader != strip {
            meaning = format!("{meaning} (of {leader})");
        }
        let meaning = meaning.trim_start();
        text.push_str(format!("\n{param:<15} {:<5} {meaning}", shown(value)).trim_end());
    }
    text
}

/// Everything about one effect unit.
fn unit_settings(state: &State, unit: Unit) -> String {
    let effect = state.effect(unit);
    let mut text = format!("{}\n\n{unit}  ", summary(state));
    let algorithm = effect.algorithm.and_then(Algorithm::get);
    text.push_str(&match (algorithm, effect.algorithm) {
        (Some(algorithm), _) => format!("{} (effect {}, {})", effect.name, algorithm.number, algorithm.name),
        (None, Some(number)) => format!("{} (effect {number}, not known)", effect.name),
        (None, None) => "does not answer".into(),
    });
    for (param, name) in UnitParam::ALL.into_iter().zip(["return", "insert", "insert-send", "insert-return"])
    {
        let value = effect[param];
        let meaning = value.get().map(|v| param.text(v)).filter(|t| *t != shown(value)).unwrap_or_default();
        text.push_str(format!("\n{name:<40} {:<5} {meaning}", shown(value)).trim_end());
    }
    for (field, value) in algorithm.iter().flat_map(|a| &a.fields).zip(&effect.values) {
        text.push_str(&format!("\n{:<40} {:<5} {} to {}", field.name, shown(*value), field.low, field.high));
    }
    text
}

fn report(state: &State) -> String {
    let mut text = summary(state);
    text.push_str("\n\nstrip level       pan  status  mute solo phase group  meter");
    for strip in Strip::all() {
        let s = state.strip(strip);
        let level = match s[Param::Level].get().and_then(level_db) {
            Some(db) => format!("{} ({db})", shown(s[Param::Level])),
            None => shown(s[Param::Level]),
        };
        let status = match s.track_status() {
            Some(TrackStatus::Mute) => "mute",
            Some(TrackStatus::Play) => "play",
            Some(TrackStatus::Arm) => "ARMED",
            Some(TrackStatus::Source) => "source",
            None => "",
        };
        let meter = s.meter.and_then(meter_db).map_or(String::new(), |db| format!("{db} dB"));
        let line = format!(
            "\n{:<5} {level:<11} {:<4} {status:<7} {:<4} {:<4} {:<5} {:<6} {meter}",
            strip.to_string(),
            shown(s[Param::Pan]),
            shown(s[Param::Mute]),
            shown(s[Param::Solo]),
            shown(s[Param::Phase]),
            shown(s[Param::FaderGroup]),
        );
        text.push_str(line.trim_end());
    }
    text
}
