//! The sequencer's song from the command line. The window keeps the song, so
//! these commands need it to be open.

use super::{Session, Switch, json};
use clap::{Subcommand, ValueEnum};
use vs_engine::{
    Clock, Command, MAX_BARS, Note, Playback, Refusal, SongCommand, State, TEMPI, key_name, key_named, place,
    tick_at,
};
use vs_link::SongFiles;

#[derive(Subcommand)]
pub enum SongAction {
    /// List the saved songs.
    List,
    /// Open a saved song.
    Open {
        name: String,
        /// Lose the changes of the song that is open.
        #[arg(long)]
        yes: bool,
    },
    /// Save the song, under another name when one is given.
    Save {
        name: Option<String>,
        /// Replace the file of another song that has this name.
        #[arg(long)]
        yes: bool,
    },
    /// Start an empty song.
    New {
        /// Lose the changes of the song that is open.
        #[arg(long)]
        yes: bool,
    },
    /// Play the song without the recorder. `transport play` plays both.
    Play,
    /// Stop the song.
    Stop,
    /// Go to a place in the song.
    Locate {
        place: String,
    },
    /// Set the tempo in beats a minute.
    Tempo {
        bpm: u16,
    },
    /// Set the length in bars.
    Bars {
        bars: u16,
    },
    /// Play the song over and over.
    Loop {
        state: Switch,
    },
    /// Put what is played on the keyboard and moved on the mixer into the playing song.
    Capture {
        state: Switch,
    },
    /// Let the song's controllers move the recorder's mixer.
    Moves {
        state: Switch,
    },
    /// Choose what keeps the time.
    Clock {
        source: Source,
    },
    Undo,
    Redo,
    /// List the notes of a channel, of the whole song or of one bar.
    Notes {
        #[arg(value_parser = channel)]
        channel: u8,
        bar: Option<u16>,
    },
    /// Put a note: `song add 2 3.1 C4`.
    Add {
        #[arg(value_parser = channel)]
        channel: u8,
        place: String,
        key: String,
        /// In ticks, 24 to a beat.
        #[arg(default_value_t = 6)]
        length: u32,
        #[arg(default_value_t = 100, value_parser = clap::value_parser!(u8).range(1..=127))]
        velocity: u8,
    },
    /// Take the note away that starts at a place.
    Remove {
        #[arg(value_parser = channel)]
        channel: u8,
        place: String,
        key: String,
    },
    /// Choose the port a channel plays on: its name, or `recorder`.
    Port {
        #[arg(value_parser = channel)]
        channel: u8,
        port: String,
    },
    /// Choose the keyboard's port: its name, or `recorder` for notes that come through the recorder.
    Keyboard {
        port: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Source {
    Computer,
    Recorder,
}

/// Channels are counted from 1 here and from 0 in the song.
fn channel(text: &str) -> Result<u8, String> {
    match text.parse::<u8>() {
        Ok(number @ 1..=16) => Ok(number - 1),
        _ => Err(format!("{text} is not a channel from 1 to 16")),
    }
}

const PLACES: &str = "A place is written as bar, beat and tick: 3, 3.2 or 3.2.12.";
const KEYS: &str = "A key is written like C4 or F#3, from C-1 to G9.";

/// Carries the wish out and returns what to print.
pub fn run(action: Option<SongAction>, as_json: bool) -> Result<String, String> {
    if let Some(SongAction::List) = action {
        let names = SongFiles::open()?.names()?;
        return Ok(if as_json { serde_json::json!(names).to_string() } else { names.join("\n") });
    }
    let session = Session::of_window()?.ok_or("VS Studio is not open. Its window keeps the song.")?;
    let state = session.desk.state();
    let (now, song) = (&state.session, &state.session.song);
    let tick = |text: &str| tick_at(text).ok_or(PLACES);
    let key = |text: &str| key_named(text).ok_or(KEYS);
    let port = |name: String| (name != "recorder").then_some(name);
    let wish = |wish| (Command::Song(wish), Vec::new());
    let mut added = None;
    let (command, mut lines): (Command, Vec<String>) = match action {
        None => return text(&state, as_json, Vec::new()),
        Some(SongAction::List) => unreachable!("handled above"),
        Some(SongAction::Open { name, yes }) => {
            let files = SongFiles::open()?;
            let (opened, moves) = files.load(&name)?;
            let open = SongCommand::Open { name: Some(name), song: opened.song, moves, confirmed: yes };
            (Command::Song(open), opened.changes)
        }
        Some(SongAction::Save { name, yes }) => {
            let name =
                name.or_else(|| now.name.clone()).ok_or("Give the song a name: vsctl song save NAME")?;
            let files = SongFiles::open()?;
            if !yes && now.name.as_ref() != Some(&name) && files.holds(&name) {
                return Err(format!("Another song is saved as {name}. Add --yes to replace it."));
            }
            let path = files.save(&name, song, now.moves)?;
            let lines = [Some(format!("Saved {}.", path.display())), song.too_big_for_atari()];
            let saved = SongCommand::Saved { name, revision: now.revision };
            (Command::Song(saved), lines.into_iter().flatten().collect())
        }
        Some(SongAction::New { yes }) => wish(SongCommand::New { confirmed: yes }),
        Some(SongAction::Play) => wish(SongCommand::Play),
        Some(SongAction::Stop) => wish(SongCommand::Stop),
        Some(SongAction::Locate { place }) => {
            let tick = tick(&place)?;
            if tick >= song.end() {
                return Err(format!("The song has {} bars.", song.bars()));
            }
            wish(SongCommand::Locate { tick })
        }
        Some(SongAction::Tempo { bpm }) if !TEMPI.contains(&bpm) => {
            return Err(format!("The tempo can be {} to {} BPM.", TEMPI.start(), TEMPI.end()));
        }
        Some(SongAction::Tempo { bpm }) => wish(SongCommand::Tempo { bpm }),
        Some(SongAction::Bars { bars }) if !(1..=MAX_BARS).contains(&bars) => {
            return Err(format!("A song has 1 to {MAX_BARS} bars."));
        }
        Some(SongAction::Bars { bars }) => wish(SongCommand::Bars { bars }),
        Some(SongAction::Loop { state }) => wish(SongCommand::Loop { on: matches!(state, Switch::On) }),
        Some(SongAction::Capture { state }) => wish(SongCommand::Capture { on: matches!(state, Switch::On) }),
        Some(SongAction::Moves { state }) => wish(SongCommand::Moves { on: matches!(state, Switch::On) }),
        Some(SongAction::Clock { source }) => wish(SongCommand::Clock {
            source: match source {
                Source::Computer => Clock::Internal,
                Source::Recorder => Clock::Recorder,
            },
        }),
        Some(SongAction::Undo) => wish(SongCommand::Undo),
        Some(SongAction::Redo) => wish(SongCommand::Redo),
        Some(SongAction::Notes { channel, bar }) => {
            if bar.is_some_and(|bar| !(1..=song.bars()).contains(&bar)) {
                return Err(format!("The song has {} bars.", song.bars()));
            }
            let bars = bar.map_or(0..song.bars(), |bar| bar - 1..bar);
            let ticks = |bar: u16| u32::from(bar) * vs_engine::TICKS_PER_BAR;
            let mut notes = song.notes(channel, ticks(bars.start), ticks(bars.end));
            notes.retain(|note| note.start >= ticks(bars.start));
            if as_json {
                return Ok(serde_json::json!(notes).to_string());
            }
            let lines: Vec<String> = notes.iter().map(Note::to_string).collect();
            let within = bar.map_or(String::new(), |bar| format!(" in bar {bar}"));
            return Ok(match lines.len() {
                0 => format!("Channel {} has no notes{within}.", channel + 1),
                _ => lines.join("\n"),
            });
        }
        Some(SongAction::Add { channel, place, key: name, length, velocity }) => {
            let note = Note { start: tick(&place)?, length, channel, key: key(&name)?, velocity };
            added = Some(note);
            wish(SongCommand::Notes { remove: Vec::new(), add: vec![note] })
        }
        Some(SongAction::Remove { channel, place: at, key: name }) => {
            let (start, key) = (tick(&at)?, key(&name)?);
            let notes = song.notes(channel, start, start.saturating_add(1));
            let Some(note) = notes.into_iter().find(|note| note.start == start && note.key == key) else {
                let (key, at) = (key_name(key), place(start));
                return Err(format!("Channel {} has no note {key} that starts at {at}.", channel + 1));
            };
            wish(SongCommand::Notes { remove: vec![note], add: Vec::new() })
        }
        Some(SongAction::Port { channel, port: name }) => {
            (Command::Synth { channel, port: port(name) }, Vec::new())
        }
        Some(SongAction::Keyboard { port: name }) => (Command::Keyboard { port: port(name) }, Vec::new()),
    };
    let asks = matches!(&command, Command::Song(SongCommand::New { .. } | SongCommand::Open { .. }));
    let state = session.confirm(command, |_| true).map_err(|why| {
        // The engine's own words, and how to go on.
        let unsaved = asks && why == Refusal::SongUnsaved.to_string();
        if unsaved { format!("{why} Add --yes to go ahead.") } else { why }
    })?;
    if let Some(Note { start, channel, key, .. }) = added {
        // As the song has it: a note is no longer than the song.
        let notes = state.session.song.notes(channel, start, start.saturating_add(1));
        lines.extend(notes.iter().find(|note| (note.start, note.key) == (start, key)).map(Note::to_string));
    }
    lines.retain(|line| !line.is_empty());
    text(&state, as_json, lines)
}

fn text(state: &State, as_json: bool, mut lines: Vec<String>) -> Result<String, String> {
    if as_json {
        // The output is the state alone. What is said besides is for a person.
        for line in lines {
            eprintln!("{line}");
        }
        return json(state);
    }
    let (now, ports) = (&state.session, &state.ports);
    let name = now.name.as_ref().map_or("Song without a name".into(), |name| format!("Song \"{name}\""));
    let (bars, bpm, events) = (now.song.bars(), now.song.bpm(), now.song.events().len());
    let saved = if now.unsaved { "  not saved" } else { "" };
    lines.push(format!("{name}  {bars} bars  {bpm} BPM  {events} events{saved}"));
    let playback = match now.playback {
        Playback::Stopped => "stopped",
        Playback::Waiting => "waiting for the recorder's clock",
        Playback::Playing => "playing",
    };
    let on = |on| if on { "on" } else { "off" };
    let clock = match now.clock {
        Clock::Internal => "computer",
        Clock::Recorder => "recorder",
    };
    lines.push(format!(
        "At {}  {playback}  loop {}  capture {}  mixer moves {}  clock {clock}",
        place(now.position),
        on(now.looping),
        on(now.capture),
        on(now.moves)
    ));
    let port = |port: &Option<String>| port.clone().unwrap_or_else(|| "recorder's port".into());
    lines.push(format!("Keyboard  {}", port(&ports.keyboard)));
    for (channel, synth) in (0..).zip(&ports.synths) {
        let notes = now.song.notes(channel, 0, now.song.end()).len();
        if notes > 0 || synth.is_some() {
            let plural = if notes == 1 { "" } else { "s" };
            lines.push(format!("Channel {}  {}  {notes} note{plural}", channel + 1, port(synth)));
        }
    }
    lines.extend(ports.troubles.iter().cloned());
    Ok(lines.join("\n"))
}
