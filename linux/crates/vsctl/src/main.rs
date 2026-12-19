//! Controls a Roland VS-1680 from the command line.
//!
//! Uses the window's connection when VS Studio runs, and its own otherwise.
//!
//! Ends with 0 when the recorder confirmed the change, with 3 when the command
//! was sent and the recorder has no way to confirm it, and with 1 otherwise.

mod recorder;
mod song;

use clap::{Parser, Subcommand, ValueEnum};
use std::{
    io::{self, Write},
    process::ExitCode,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use vs_engine::{COLUMN, Command, EditStatus, Link as Status, Motion, Record, State, Value};
use vs_link::{Client, Desk, Link, LinkError, Options, RouteFiles, Target, ports, settings_file};
use vs_proto::{
    Algorithm, AudioRead, Edit, FULL_SCALE, InsertPart, MAX_BLOCK, MAX_STEP, Mmc, Param, Routes, Span, Strip,
    TrackStatus, Unit, UnitParam, VTrack, level_db, meter_db, parse_time, time_text,
};

/// Time for a command to be carried out and read back.
const CONFIRM: Duration = Duration::from_secs(6);
/// The same for all 416 routing switches.
const RESTORE: Duration = Duration::from_secs(40);
/// The time until an edit of audio is confirmed or given up.
const EDIT: Duration = Duration::from_secs(20);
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
    Status {
        strip: Option<Strip>,
        /// Show what is known now and do not wait for the recorder. Of use
        /// while the window is open, which has asked the recorder already.
        #[arg(long, conflicts_with = "strip")]
        now: bool,
    },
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
    /// Put the place where the recorder stands into locator 1 to 8.
    Store {
        #[arg(value_parser = clap::value_parser!(u8).range(1..=8))]
        locator: u8,
        /// Needed: it replaces what the locator holds.
        #[arg(long)]
        yes: bool,
    },
    /// Switch the recorder's meter messages.
    Meters { state: Switch },
    /// Show the recorder's MIDI settings, its song and how many songs its drive holds.
    Recorder {
        #[command(subcommand)]
        action: Option<recorder::RecorderAction>,
    },
    /// Choose what the recorder sends as its clock: `sync mtc --yes`, `sync clock --yes`.
    ///
    /// Not while the recorder runs. The setting is read back.
    Sync {
        generator: recorder::Generator,
        /// Needed, because other devices may follow this clock.
        #[arg(long)]
        yes: bool,
    },
    /// Save and recall the levels and pans of the 16 tracks.
    #[command(subcommand)]
    Mix(recorder::MixAction),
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
    /// Show, rename and edit the audio on V-Tracks, t1v1 to t16v16.
    ///
    /// Times are seconds, `1:02.345`, or the recorder's blocks, `2000b`.
    #[command(subcommand)]
    Audio(AudioAction),
    /// Show or choose the Akai MIDImix whose faders move the recorder's: `surface "MIDI Mix MIDI 1"`.
    ///
    /// The window reads it, so it has to be open.
    Surface {
        /// Its port, or `none`.
        port: Option<String>,
    },
    /// List the effects that can be loaded, or the fields of one.
    Effects { number: Option<u8> },
    /// Show, change and play the sequencer's song, which the window keeps.
    ///
    /// Places are bar, beat and tick: 3, 3.2 or 3.2.12. Keys are written
    /// like C4 or F#3. Channels are 1 to 16.
    Song {
        #[command(subcommand)]
        action: Option<song::SongAction>,
    },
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
enum AudioAction {
    /// Show the name of a V-Track and how many pieces of audio it has.
    Show { take: VTrack },
    /// Show its level over a time. The recorder needs about 40 s for a minute of audio.
    Wave {
        take: VTrack,
        start: String,
        end: String,
        /// Into how many parts the time is divided.
        #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u16).range(1..=4096))]
        points: u16,
    },
    /// Copy a part to another place, over what is there.
    Copy(Transfer),
    /// Move a part to another place, over what is there.
    Move(Transfer),
    /// Open a silent gap. What follows moves later.
    Insert(Part),
    /// Take a part out. What follows moves earlier.
    Cut(Part),
    /// Silence a part.
    Erase(Part),
    /// Exchange all audio of two V-Tracks.
    Swap {
        a: VTrack,
        b: VTrack,
        #[command(flatten)]
        sure: Sure,
    },
    /// Take back the recorder's last change, even when that was a recording.
    Undo(Sure),
    /// Make it again.
    Redo(Sure),
    /// Give a V-Track another name.
    Rename {
        take: VTrack,
        name: String,
        #[command(flatten)]
        sure: Sure,
    },
}

#[derive(clap::Args)]
struct Sure {
    /// Needed, because this changes the song on the recorder.
    #[arg(long)]
    yes: bool,
}

#[derive(clap::Args)]
struct Part {
    take: VTrack,
    start: String,
    end: String,
    #[command(flatten)]
    sure: Sure,
}

#[derive(clap::Args)]
struct Transfer {
    from: VTrack,
    start: String,
    end: String,
    to: VTrack,
    /// Where the part begins there.
    at: String,
    #[command(flatten)]
    sure: Sure,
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
    /// The window's connection, when the window is open.
    fn of_window() -> Result<Option<Self>, String> {
        let (wake, changes) = mpsc::channel();
        // The receiver is dropped only when the program ends.
        let waker = move || _ = wake.send(());
        let client = Client::connect(None, Some(Box::new(waker))).map_err(|e| e.to_string())?;
        Ok(client.map(|client| Self { desk: Box::new(client), changes }))
    }

    fn open(port: Option<String>) -> Result<Self, String> {
        let text = |e: LinkError| e.to_string();
        if let Some(session) = Self::of_window()? {
            return Ok(session);
        }
        let (wake, changes) = mpsc::channel();
        let link = Link::start(Options {
            target: port.map_or(Target::Auto, Target::Named),
            runtime_dir: None,
            settings: settings_file(),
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

/// Chooses the mixer with faders of its own when a port is given, and tells
/// which tracks it works and where its controls wait.
fn surface(port: Option<String>, as_json: bool) -> Result<String, String> {
    let session = Session::of_window()?.ok_or("VS Studio is not open. Its window reads the mixer.")?;
    let state = match port {
        None => session.desk.state(),
        Some(name) => {
            let port = (name != "none").then_some(name);
            let settled = |s: &State| port.is_none() && !s.surface.open || port.is_some() && s.surface.open;
            session.confirm(Command::Surface { port: port.clone() }, settled).map_err(|why| {
                let troubles = session.desk.state().ports.troubles.clone();
                port.as_ref()
                    .and_then(|name| troubles.into_iter().find(|t| t.starts_with(name)))
                    .unwrap_or(why)
            })?
        }
    };
    if as_json {
        return json(&state);
    }
    let Some(name) = &state.ports.surface else { return Ok("No mixer is chosen.".into()) };
    let first = state.surface.first() + 1;
    let works =
        if state.surface.open { format!("tracks {first} to {}", first + 7) } else { "not open".into() };
    let mut lines = vec![format!("{name}  {works}")];
    for strip in Strip::all().filter(|strip| state.surface.works(*strip)) {
        for param in COLUMN {
            if let Some((at, now)) = state.waiting(strip, param).zip(state.strip(strip)[param].get()) {
                let way = if at < now { "up" } else { "down" };
                lines.push(format!("{strip} {}  at {at}, takes over at {now}: {way}", param.name()));
            }
        }
    }
    lines.extend(state.ports.troubles.iter().filter(|t| t.starts_with(name)).cloned());
    Ok(lines.join("\n"))
}

/// Returns a note when the recorder cannot confirm what was sent.
fn run(mut args: Args) -> Result<Option<&'static str>, String> {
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
    if let Action::Song { action } = args.action {
        print(&mut out, song::run(action, args.json)?)?;
        return Ok(None);
    }
    if let Action::Surface { port } = args.action {
        print(&mut out, surface(port, args.json)?)?;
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
    match &args.action {
        Action::Recorder { action } => recorder::missing_yes(action.as_ref(), None)?,
        Action::Sync { yes, .. } => recorder::missing_yes(None, Some(*yes))?,
        Action::Mix(recorder::MixAction::List) => {
            for name in recorder::list()? {
                print(&mut out, name)?;
            }
            return Ok(None);
        }
        Action::Mix(recorder::MixAction::Restore { yes: false, .. }) => {
            return Err("This replaces the levels and pans of the 16 tracks. Add --yes to go ahead.".into());
        }
        _ => {}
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
    if let Action::Status { now: true, .. } = args.action {
        let state = session.desk.state();
        print(&mut out, if args.json { json(&state)? } else { report(&state) })?;
        return Ok(None);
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
    let about_recorder = match args.action {
        Action::Recorder { action: None } => Some(recorder::show(&session)?),
        Action::Recorder { action: Some(recorder::RecorderAction::Rename { ref title, .. }) } => {
            Some(recorder::rename(&session, title.clone())?)
        }
        Action::Sync { generator, .. } => Some(recorder::sync(&session, generator)?),
        Action::Mix(action) => {
            print(&mut out, recorder::mix(&session, action)?)?;
            return Ok(None);
        }
        other => {
            args.action = other;
            None
        }
    };
    if let Some(state) = about_recorder {
        print(&mut out, if args.json { json(&state)? } else { recorder::text(&state) })?;
        return Ok(None);
    }
    let state = session.online(|strip, param| match &args.action {
        Action::Status { strip: Some(one), .. } => strip == *one,
        Action::Set { strip: one, param: setting, .. } => {
            strip == *one && (param == *setting || param == Param::Link)
        }
        Action::Status { .. } if args.json => true,
        Action::Routes(_) => matches!(param, Param::Route(_)),
        Action::Fx { .. } | Action::Audio(_) => false,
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
        Action::Ports
        | Action::Watch
        | Action::Transport { .. }
        | Action::Effects { .. }
        | Action::Recorder { .. }
        | Action::Sync { .. }
        | Action::Mix(_)
        | Action::Surface { .. }
        | Action::Song { .. } => {
            unreachable!("handled above")
        }
        Action::Fx { unit, action } => {
            let (state, note) = effect(&session, unit, action)?;
            let text = if args.json { json(&state)? } else { unit_settings(&state, unit) };
            print(&mut out, text)?;
            return Ok(note);
        }
        Action::Audio(action) => {
            let (state, text) = audio(&session, action)?;
            print(&mut out, if args.json { json(&state)? } else { text })?;
            return Ok(None);
        }
        Action::Status { strip: Some(strip), .. } if !args.json => {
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
        Action::Store { yes: false, locator } => {
            return Err(format!("This replaces the place in locator {locator}. Add --yes to go ahead."));
        }
        Action::Store { locator, yes: true } => {
            let command = Command::Transport { action: Mmc::Store(locator - 1), confirmed: true };
            session.desk.send(command).map_err(|e| e.to_string())?;
            note = Some("The recorder does not confirm this. Recall the locator to check it.");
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

fn audio(session: &Session, action: AudioAction) -> Result<(Arc<State>, String), String> {
    let state = session.until(CONFIRM, |s| s.position.is_some()).map_err(|s| s.notice.clone())?;
    let rate = state.position.ok_or("The recorder did not report its position.")?.sample_rate;
    let time = |text: &str| {
        parse_time(text, rate).ok_or_else(|| {
            format!("\"{text}\" is not a time. Use seconds, 1:02.345, or blocks such as 2000b.")
        })
    };
    let span = |start: &str, end: &str| {
        let span = Span { start: time(start)?, end: time(end)? };
        if span.blocks() > 0 { Ok(span) } else { Err("The end has to be later than the start.".to_owned()) }
    };
    let transfer = |t: &Transfer| Ok::<_, String>((t.from, span(&t.start, &t.end)?, t.to, time(&t.at)?));
    let (edit, sure) = match action {
        AudioAction::Show { take } => {
            session.desk.send(Command::Audio(AudioRead::Name { take })).map_err(|e| e.to_string())?;
            let known = |s: &State| s.audio.names.contains_key(&take) && s.audio.events.contains_key(&take);
            let state = session.confirm(Command::Audio(AudioRead::Events { take }), known)?;
            let text =
                format!("{take}  \"{}\"  {} pieces", state.audio.names[&take], state.audio.events[&take]);
            return Ok((state, text));
        }
        AudioAction::Wave { take, start, end, points } => {
            return wave(session, take, span(&start, &end)?, points.into(), rate);
        }
        AudioAction::Copy(t) => {
            let (from, span, to, at) = transfer(&t)?;
            (Edit::Copy { from, span, to, at }, t.sure)
        }
        AudioAction::Move(t) => {
            let (from, span, to, at) = transfer(&t)?;
            (Edit::Move { from, span, to, at }, t.sure)
        }
        AudioAction::Insert(p) => (Edit::Insert { take: p.take, span: span(&p.start, &p.end)? }, p.sure),
        AudioAction::Cut(p) => (Edit::Cut { take: p.take, span: span(&p.start, &p.end)? }, p.sure),
        AudioAction::Erase(p) => (Edit::Erase { take: p.take, span: span(&p.start, &p.end)? }, p.sure),
        AudioAction::Swap { a, b, sure } => (Edit::Swap { a, b }, sure),
        AudioAction::Undo(sure) => (Edit::Undo, sure),
        AudioAction::Redo(sure) => (Edit::Redo, sure),
        AudioAction::Rename { take, name, sure } => (Edit::Rename { take, name }, sure),
    };
    if edit.message().is_none() {
        return Err("The recorder cannot do this. Names have up to 16 plain characters.".into());
    }
    let (title, text) = edit.words(rate);
    if !sure.yes {
        return Err(format!("{title} {text} Add --yes to go ahead."));
    }
    let number = session.desk.send(Command::Edit { edit, confirmed: true }).map_err(|e| e.to_string())?;
    let ended = |s: &State| {
        s.commands >= number && s.audio.edit.as_ref().is_none_or(|e| e.number != number || !e.is_open())
    };
    let state = session.until(EDIT, ended).map_err(|s| format!("Sent, but not confirmed. {}", s.notice))?;
    match state.audio.edit.as_ref().filter(|e| e.number == number) {
        Some(edit) if edit.status == EditStatus::Confirmed => {
            let text = edit.to_string();
            Ok((state, text))
        }
        Some(edit) => Err(edit.to_string()),
        None => Err("Another edit was made meanwhile. Look at the recorder.".into()),
    }
}

fn wave(
    session: &Session,
    take: VTrack,
    span: Span,
    points: u32,
    rate: u32,
) -> Result<(Arc<State>, String), String> {
    let step = span.blocks().div_ceil(points);
    // Whole steps, and none of them past the last block.
    let room = (MAX_BLOCK - span.start) / step;
    let points = span.blocks().div_ceil(step).min(room) as u16;
    let step = u16::try_from(step).ok().filter(|step| *step < MAX_STEP && points > 0);
    let step = step.ok_or("Take a shorter time or more points.")?;
    let read = Command::Audio(AudioRead::Wave { take, start: span.start, step, points });
    let limit = CONFIRM + Duration::from_secs(u64::from(span.blocks()) / 2000);
    let number = session.desk.send(read).map_err(|e| e.to_string())?;
    let ours = |s: &State| s.audio.wave.clone().filter(|wave| wave.number == number);
    let done = |s: &State| {
        s.commands >= number && ours(s).is_none_or(|w| w.failed || w.points.len() == usize::from(points))
    };
    let state =
        session.until(limit, done).map_err(|s| format!("The waveform did not arrive. {}", s.notice))?;
    let wave = ours(&state).ok_or("VS Studio asked for another waveform meanwhile. Try again.")?;
    if wave.failed {
        return Err(state.notice.clone());
    }
    let lines = wave.points.iter().enumerate().map(|(i, peak)| {
        let at = time_text(span.start + i as u32 * u32::from(step), rate);
        match peak {
            0 => format!("{at:>12}  nothing reported"),
            _ => {
                let db = i32::from(*peak) - i32::from(FULL_SCALE);
                format!("{at:>12}  {db:>4} dB  {}", "#".repeat(usize::try_from((db + 60) / 2).unwrap_or(0)))
            }
        }
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    Ok((state, text))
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
            // The recorder gives no position while it plays.
            let about = if state.position_counted { "about " } else { "" };
            format!(
                "{about}{:02}:{:02}:{:02}.{:03}",
                ms / 3_600_000,
                ms / 60_000 % 60,
                ms / 1000 % 60,
                ms % 1000
            )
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
