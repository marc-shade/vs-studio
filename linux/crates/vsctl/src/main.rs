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
use vs_link::{Client, Desk, Link, LinkError, Options, Target, ports};
use vs_proto::{Mmc, Param, Strip, TrackStatus, level_db, meter_db};

/// Time for a command to be carried out and read back.
const CONFIRM: Duration = Duration::from_secs(6);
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
    /// Show the recorder, the song and every strip.
    Status,
    /// Print a line whenever something changes, until interrupted.
    Watch,
    /// Read every mixer value again.
    Read,
    /// Change a strip: `set t3 level 100`. Strips are t1 to t16 and i1 to i10.
    Set { strip: Strip, param: Control, value: u8 },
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
}

#[derive(Clone, Copy, ValueEnum)]
enum Control {
    Level,
    Pan,
    Mute,
    Solo,
    Phase,
    Group,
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

    fn online(&self) -> Result<Arc<State>, String> {
        self.until(Duration::from_secs(15), |s| {
            s.link == Status::Online
                && s.motion != Motion::Unknown
                && Strip::all().all(|strip| {
                    Param::ALL
                        .into_iter()
                        .all(|p| strip.address(p).is_none() || s.strip(strip).get(p) != Value::Unknown)
                })
        })
        .map_err(|s| s.notice.clone())
    }

    /// Sends a command and waits until the recorder shows its result.
    fn confirm(&self, command: Command, done: impl Fn(&State) -> bool) -> Result<Arc<State>, String> {
        let number = self.desk.send(command).map_err(|e| e.to_string())?;
        // An older state may look like the result.
        self.until(CONFIRM, |s| s.commands >= number && done(s))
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
    let state = session.online()?;
    let status = |track: Strip, status| match track {
        Strip::Track(n) => {
            let command = Command::Track { track: n, status };
            session.confirm(command, |s| match s.strip(track).status {
                Value::Reported(v) => TrackStatus::from_register(v) == Some(status),
                _ => false,
            })
        }
        Strip::Input(_) => Err("Only tracks have this; inputs do not.".into()),
    };
    let mut note = None;
    let state = match args.action {
        Action::Ports | Action::Watch | Action::Transport { .. } => unreachable!("handled above"),
        Action::Status => state,
        Action::Read => {
            session.confirm(Command::ReadMixer, |s| !s.reading)?;
            session.online()?
        }
        Action::Set { strip, param, value } => {
            let param = match param {
                Control::Level => Param::Level,
                Control::Pan => Param::Pan,
                Control::Mute => Param::Mute,
                Control::Solo => Param::Solo,
                Control::Phase => Param::Phase,
                Control::Group => Param::FaderGroup,
            };
            session.confirm(Command::Set { strip, param, value }, |s| {
                s.strip(strip).get(param) == Value::Reported(value)
            })?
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
        Action::Meters { state } => {
            let on = state == Switch::On;
            session.confirm(Command::Meters { on }, |s| s.meters_on == Value::Reported(on.into()))?
        }
    };
    print(&mut out, if args.json { json(&state)? } else { report(&state) })?;
    Ok(note)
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

fn report(state: &State) -> String {
    let mut text = summary(state);
    text.push_str("\n\nstrip level       pan  status  mute solo phase group  meter");
    let shown = |value: Value| match value {
        Value::Unknown => "--".into(),
        Value::Sent(v) => format!("{v}?"),
        Value::Reported(v) => v.to_string(),
    };
    for strip in Strip::all() {
        let s = state.strip(strip);
        let level = match s.level.get().and_then(level_db) {
            Some(db) => format!("{} ({db})", shown(s.level)),
            None => shown(s.level),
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
            shown(s.pan),
            shown(s.mute),
            shown(s.solo),
            shown(s.phase),
            shown(s.fader_group),
        );
        text.push_str(line.trim_end());
    }
    text
}
