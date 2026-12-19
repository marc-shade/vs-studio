//! The recorder itself from the command line: its MIDI settings, the title of
//! its song, what it sends as clock, and mixes of levels and pans.

use super::{CONFIRM, EDIT, Session};
use clap::{Subcommand, ValueEnum};
use std::sync::Arc;
use vs_engine::{Command, State, TaskStatus, Value};
use vs_link::MixFiles;
use vs_proto::{Mix, Param, Setup, Strip, SyncGen, title_bytes};

#[derive(Subcommand)]
pub enum RecorderAction {
    /// Give the song that is open on the recorder another title.
    ///
    /// The title is read before and after. Not while the recorder runs.
    Rename {
        /// 1 to 12 letters, digits or signs of the keyboard.
        title: String,
        /// Needed, because this changes the song on the recorder.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Generator {
    /// MIDI time code.
    Mtc,
    /// MIDI clock, which the sequencer's song follows.
    Clock,
}

#[derive(Subcommand)]
pub enum MixAction {
    /// List the saved mixes.
    List,
    /// Save the levels and pans of the 16 tracks. An older mix of this name is kept as NAME.bak.
    Save { name: String },
    /// Set the levels and pans of the 16 tracks from a saved mix.
    ///
    /// Both rows are read back. The mix from before is saved as
    /// "Before recall 1", 2 and so on.
    Restore {
        /// A saved name, or the path of a VSMIX.SYX from the Atari with a / in it.
        name: String,
        /// Needed, because this replaces 16 levels and 16 pans.
        #[arg(long)]
        yes: bool,
    },
}

/// Sends a question and waits for all of its answer.
fn read(
    session: &Session,
    command: Command,
    done: impl Fn(&State) -> bool,
    what: &str,
) -> Result<Arc<State>, String> {
    let number = session.desk.send(command).map_err(|e| e.to_string())?;
    session
        .until(CONFIRM, |s| s.commands >= number && done(s))
        .map_err(|_| format!("The recorder did not report {what}."))
}

fn read_setup(session: &Session) -> Result<Arc<State>, String> {
    let all = |s: &State| s.setup.iter().all(|v| matches!(v, Value::Reported(_)));
    read(session, Command::ReadSetup, all, "its MIDI settings")
}

/// Makes a change that the recorder is asked about afterwards, and waits for the answer.
fn change(session: &Session, command: Command) -> Result<Arc<State>, String> {
    let number = session.desk.send(command).map_err(|e| e.to_string())?;
    let ended = |s: &State| s.task.as_ref().is_some_and(|task| task.number == number && !task.is_open());
    let state = session.until(EDIT, ended).map_err(|s| format!("Sent, but not confirmed. {}", s.notice))?;
    match state.task.as_ref().map(|task| task.status) {
        Some(TaskStatus::Confirmed) => Ok(state),
        _ => Err(state.notice.clone()),
    }
}

/// The MIDI settings, the title and the number of songs, read now.
pub fn show(session: &Session) -> Result<Arc<State>, String> {
    session.online(|_, _| false)?;
    read_setup(session)?;
    read(session, Command::ReadSong, |s| s.songs.is_some() && s.song.is_some(), "its song")
}

pub fn text(state: &State) -> String {
    let model = if state.identity.is_some_and(|i| i.is_vs1680()) { "Roland VS-1680" } else { "Recorder" };
    let song = state.song.as_deref().unwrap_or("--");
    let songs = state.songs.map_or("--".into(), |n| n.to_string());
    let mut text = format!("{model}\n\nSong            {song}\nSongs on drive  {songs}\n");
    for setting in Setup::ALL {
        let value = match state.setup(setting) {
            Value::Reported(v) => setting.text(v),
            _ => "--".into(),
        };
        text.push_str(&format!("\n{:<16}{value}", setting.name()));
    }
    text
}

/// What a command needs before the recorder is asked anything.
pub fn missing_yes(rename: Option<&RecorderAction>, sync: Option<bool>) -> Result<(), String> {
    if let Some(RecorderAction::Rename { title, yes }) = rename {
        if title_bytes(title).is_none() {
            return Err(
                "A title has 1 to 12 letters, digits or signs of the keyboard, and not only spaces.".into()
            );
        }
        if !yes {
            return Err("This renames the song on the recorder. Add --yes to go ahead.".into());
        }
    }
    if sync == Some(false) {
        return Err("This changes what the recorder sends as its clock. Add --yes to go ahead.".into());
    }
    Ok(())
}

pub fn rename(session: &Session, title: String) -> Result<Arc<State>, String> {
    let state = show(session)?;
    let from = state.song.clone().expect("just read");
    change(session, Command::RenameSong { from, title, confirmed: true })
}

pub fn sync(session: &Session, generator: Generator) -> Result<Arc<State>, String> {
    session.online(|_, _| false)?;
    read_setup(session)?;
    let generator = match generator {
        Generator::Mtc => SyncGen::Mtc,
        Generator::Clock => SyncGen::Clock,
    };
    change(session, Command::Sync { generator, confirmed: true })
}

/// The levels and pans of the 16 tracks, read now, as `pick` takes each value.
fn mix_now(session: &Session, pick: fn(Value) -> Option<u8>) -> Result<(Mix, u8), String> {
    let rows = |strip: Strip, param: Param| {
        matches!(strip, Strip::Track(_)) && matches!(param, Param::Level | Param::Pan)
    };
    session.online(rows)?;
    session.confirm(Command::ReadMixer, |s| !s.reading)?;
    let state = session.online(rows)?;
    let mut mix = Mix { levels: [0; 16], pans: [0; 16] };
    for track in 0..16 {
        let strip = state.strip(Strip::Track(track));
        let (Some(level), Some(pan)) = (pick(strip[Param::Level]), pick(strip[Param::Pan])) else {
            return Err("The recorder did not report all levels and pans.".into());
        };
        (mix.levels[usize::from(track)], mix.pans[usize::from(track)]) = (level, pan);
    }
    Ok((mix, state.device))
}

/// The mix kept before a recall: as the recorder reported it, with no value in doubt.
fn mix_before(session: &Session) -> Result<(Mix, u8), String> {
    mix_now(session, |value| match value {
        Value::Reported(value) => Some(value),
        _ => None,
    })
}

pub fn mix(session: &Session, action: MixAction) -> Result<String, String> {
    mix_in(session, &MixFiles::open()?, action)
}

fn mix_in(session: &Session, files: &MixFiles, action: MixAction) -> Result<String, String> {
    match action {
        MixAction::List => unreachable!("handled before"),
        MixAction::Save { name } => {
            let (mix, device) = mix_now(session, Value::get)?;
            Ok(format!("Saved as {}", files.save(&name, &mix, device)?.display()))
        }
        MixAction::Restore { name, .. } => {
            let (before, device) = mix_before(session)?;
            let mix = if name.contains('/') {
                MixFiles::read(name.as_ref(), device)?
            } else {
                files.load(&name, device)?
            };
            let before = files.save_before_recall(&before, device)?;
            change(session, Command::RecallMix { mix, confirmed: true })
                .map_err(|why| format!("{why} The mix from before is saved as \"{before}\"."))?;
            Ok("The recorder confirmed all 16 levels and pans.".into())
        }
    }
}

pub fn list() -> Result<Vec<String>, String> {
    MixFiles::open()?.names()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use vs_engine::{Link, Motion};
    use vs_link::{Desk, SendError};

    /// A recorder whose read of the mixer leaves the pan of track 5 in doubt.
    struct Doubt(Mutex<State>);

    impl Desk for Doubt {
        fn state(&self) -> Arc<State> {
            Arc::new(self.0.lock().unwrap().clone())
        }
        fn send(&self, command: Command) -> Result<u64, SendError> {
            let mut state = self.0.lock().unwrap();
            if command == Command::ReadMixer {
                state.strips[Strip::Track(4).index()][Param::Pan] = Value::Sent(64);
            }
            state.commands += 1;
            Ok(state.commands)
        }
    }

    #[test]
    fn a_mix_with_a_value_in_doubt_is_not_kept_before_a_recall() {
        let mut state = State { link: Link::Online, device: 16, motion: Motion::Stopped, ..State::default() };
        for track in 0..16 {
            let strip = &mut state.strips[Strip::Track(track).index()];
            (strip[Param::Level], strip[Param::Pan]) = (Value::Reported(100), Value::Reported(64));
        }
        let (_wake, changes) = mpsc::channel();
        let session = Session { desk: Box::new(Doubt(Mutex::new(state))), changes };
        let refused = Some("The recorder did not report all levels and pans.");
        assert_eq!(mix_before(&session).err().as_deref(), refused);

        // A restore with such a read keeps nothing and sends nothing.
        let folder = std::env::temp_dir().join(format!("vsctl-mix-doubt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let files = MixFiles::at(folder.clone());
        files.save("Studio A", &Mix { levels: [23; 16], pans: [60; 16] }, 16).unwrap();
        let restore = MixAction::Restore { name: "Studio A".into(), yes: true };
        assert_eq!(mix_in(&session, &files, restore).err().as_deref(), refused);
        assert_eq!(files.names(), Ok(vec!["Studio A".to_owned()]));
        assert_eq!(session.desk.state().commands, 2, "two reads and no recall");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
