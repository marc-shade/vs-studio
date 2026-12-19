//! The ports of the keyboard and the synthesizers.

use crate::{
    port::{Input, Output, PortInfo, Source},
    settings::Settings,
    worker::Event,
};
use std::{collections::BTreeMap, sync::mpsc::Sender};
use vs_engine::{Keys, Played};

struct Synth {
    output: Output,
    /// What it was told to hold down.
    keys: Keys,
}

/// Ports plugged in now, without the recorder's.
#[derive(Default)]
pub(crate) struct Present {
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
}

#[derive(Default)]
pub(crate) struct Synths {
    open: BTreeMap<String, Synth>,
    /// The releases that a port did not get before it went away. It gets
    /// them when it is back, whoever opens it, also when it is not chosen
    /// any more.
    owed: BTreeMap<String, Vec<[u8; 3]>>,
    keyboard: Option<(String, Input)>,
    /// Tells the keyboard's bytes from those of one that was closed.
    generation: u64,
}

impl Synths {
    /// Opens what is chosen and plugged in, and closes the rest. Returns a
    /// sentence for every choice that cannot be used now. `recorder` is open
    /// already, as the port of that name.
    pub fn look_after(
        &mut self,
        chosen: &Settings,
        present: &Present,
        recorder: Option<&str>,
        events: &Sender<Event>,
    ) -> Vec<String> {
        let mut troubles = Vec::new();
        // What the recorder's port took over is closed here, after its keys.
        let on = |name: &str, channel: u8| {
            recorder != Some(name) && chosen.synths[usize::from(channel)].as_deref() == Some(name)
        };
        let owed = &mut self.owed;
        self.open.retain(|name, synth| {
            let mut after = synth.keys.clone();
            let offs = after.release(|channel| !on(name, channel));
            let here = synth.output.is_present(&present.outputs);
            if here && offs.iter().all(|off| synth.output.send(off).is_ok()) {
                synth.keys = after;
                return (0..16).any(|channel| on(name, channel));
            }
            owed.entry(name.clone()).or_default().extend(synth.keys.release(|_| true));
            false
        });
        let mut names: Vec<_> = chosen.synths.iter().flatten().collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            if recorder == Some(name) || self.open.contains_key(name) {
                continue;
            }
            match Output::open(name, &present.outputs) {
                Ok(mut output) => {
                    let offs = self.take_owed(name);
                    if offs.iter().all(|off| output.send(off).is_ok()) {
                        self.open.insert(name.clone(), Synth { output, keys: Keys::default() });
                    } else {
                        self.owe(name, offs);
                        troubles.push(format!("{name} does not take what is sent to it."));
                    }
                }
                Err(why) => troubles.push(why),
            }
        }
        // Releases also go to a port that is not open, as one that is not
        // chosen any more. It is opened only for them.
        let away: Vec<_> = self
            .owed
            .keys()
            .filter(|name| recorder != Some(name) && !self.open.contains_key(*name))
            .cloned()
            .collect();
        for name in away {
            // Not there yet: tried again at the next look.
            let Ok(mut output) = Output::open(&name, &present.outputs) else { continue };
            let offs = self.take_owed(&name);
            if !offs.iter().all(|off| output.send(off).is_ok()) {
                self.owe(&name, offs);
            }
        }

        let wanted = chosen.keyboard.as_deref();
        let same = |open: &(String, Input)| {
            wanted == Some(&open.0) && recorder != Some(&open.0) && open.1.is_present(&present.inputs)
        };
        if self.keyboard.as_ref().is_some_and(|open| !same(open)) {
            // What is still on its way from there is nobody's any more.
            self.keyboard = None;
            self.generation += 1;
        }
        match wanted {
            // Its notes arrive with the recorder's messages.
            Some(name) if recorder == Some(name) || self.keyboard.is_some() => {}
            Some(name) => {
                self.generation += 1;
                match Input::open(name, &present.inputs, Source::Keyboard, self.generation, events.clone()) {
                    Ok(input) => self.keyboard = Some((name.into(), input)),
                    Err(why) => troubles.push(why),
                }
            }
            None => {}
        }
        troubles
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn has_keyboard(&self) -> bool {
        self.keyboard.is_some()
    }

    /// The keyboard's pipe ended.
    pub fn keyboard_closed(&mut self) {
        self.keyboard = None;
    }

    /// Releases that `port` did not get.
    pub fn owe(&mut self, port: &str, offs: Vec<[u8; 3]>) {
        if !offs.is_empty() {
            self.owed.entry(port.into()).or_default().extend(offs);
        }
    }

    pub fn take_owed(&mut self, port: &str) -> Vec<[u8; 3]> {
        self.owed.remove(port).unwrap_or_default()
    }

    /// Sends to the chosen port. A keyboard does not get its own notes back.
    pub fn play(&mut self, port: &str, played: &Played) {
        let own = self.keyboard.as_ref().is_some_and(|(name, _)| name == port);
        if own && played.from_keyboard {
            return;
        }
        let Some(synth) = self.open.get_mut(port) else { return };
        let before = synth.keys.clone();
        // The release of a key that was struck on another port says nothing here.
        if !synth.keys.follow(&played.message) || synth.output.send(&played.message).is_ok() {
            return;
        }
        // Opened again at the next look, or reported then.
        self.open.remove(port);
        self.owe(port, { before }.release(|_| true));
    }
}

impl Drop for Synths {
    fn drop(&mut self) {
        for synth in self.open.values_mut() {
            for off in synth.keys.release(|_| true) {
                // Nobody is left to hear about an error.
                let _ = synth.output.send(&off);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, File, OpenOptions},
        io::Read,
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
        process::Command,
        sync::mpsc,
    };

    /// No trouble.
    const NONE: [String; 0] = [];

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vs-synths-unit-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The other end of a pipe, which does not wait for bytes.
    fn end(path: &str) -> File {
        OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(path).unwrap()
    }

    fn pipe(dir: &Path, name: &str) -> (String, File) {
        let path = dir.join(name);
        assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
        let path = path.to_str().unwrap().to_owned();
        let end = end(&path);
        (path, end)
    }

    fn heard(end: &mut File) -> Vec<u8> {
        let mut bytes = vec![0; 256];
        let count = end.read(&mut bytes).unwrap_or(0);
        bytes.truncate(count);
        bytes
    }

    fn note(message: &[u8]) -> Played {
        Played {
            channel: message[0] & 15,
            message: message.to_vec(),
            synth_only: false,
            from_keyboard: false,
            ends_nothing: false,
        }
    }

    /// The search for the recorder can come to a port that plays a
    /// synthesizer or is the keyboard.
    #[test]
    fn a_port_the_recorder_takes_over_is_released_and_closed() {
        let _alone = crate::alone();
        let dir = folder("taken");
        let ((out, mut at_out), (keys, _at_keys)) = (pipe(&dir, "out"), pipe(&dir, "keys"));
        let mut chosen = Settings::default();
        (chosen.synths[2], chosen.keyboard) = (Some(out.clone()), Some(keys.clone()));
        let (events, _inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        assert!(synths.has_keyboard());
        // Struck twice, released once, and a release for a key that is not down.
        for message in [[0x92, 60, 100], [0x92, 60, 90], [0x92, 64, 100], [0x82, 64, 0], [0x82, 70, 0]] {
            synths.play(&out, &note(&message));
        }
        assert_eq!(heard(&mut at_out), [0x92, 60, 100, 0x92, 60, 90, 0x92, 64, 100, 0x82, 64, 0]);

        let keyboard = synths.generation();
        assert_eq!(synths.look_after(&chosen, &present, Some(&keys), &events), NONE);
        assert!(!synths.has_keyboard(), "its bytes come with the recorder's now");
        assert_ne!(synths.generation(), keyboard, "and what was on its way from there is not the keyboard's");
        assert_eq!(heard(&mut at_out), [0; 0], "the synthesizer is not the recorder's port");
        synths.look_after(&chosen, &present, Some(&out), &events);
        assert_eq!(heard(&mut at_out), [0x82, 60, 0, 0x82, 60, 0]);
        assert!(synths.open.is_empty());
        // And it is opened again when the recorder is found elsewhere.
        synths.look_after(&chosen, &present, None, &events);
        assert!(synths.open.contains_key(&out) && synths.has_keyboard());
        assert_eq!(heard(&mut at_out), [0; 0]);
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_port_that_went_away_gets_its_releases_when_it_is_back() {
        let _alone = crate::alone();
        let dir = folder("away");
        let (out, mut at_out) = pipe(&dir, "out");
        let mut chosen = Settings::default();
        chosen.synths[2] = Some(out.clone());
        let (events, _inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        synths.look_after(&chosen, &present, None, &events);
        synths.play(&out, &note(&[0x92, 60, 100]));
        synths.play(&out, &note(&[0xB2, 64, 127]));
        assert_eq!(heard(&mut at_out).len(), 6);
        // Unplugged. The release finds nobody.
        drop(at_out);
        synths.play(&out, &note(&[0x82, 60, 0]));
        assert!(synths.open.is_empty());
        assert_eq!(synths.look_after(&chosen, &present, None, &events).len(), 1);
        synths.play(&out, &note(&[0x92, 61, 100]));
        let mut at_out = end(&out);
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        assert_eq!(heard(&mut at_out), [0x82, 60, 0, 0xB2, 64, 0], "and nothing of what it never heard");
        // Closed and opened once more.
        synths.look_after(&chosen, &present, Some(&out), &events);
        synths.look_after(&chosen, &present, None, &events);
        assert!(synths.open.contains_key(&out));
        assert_eq!(heard(&mut at_out), [0; 0], "once");
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A path can name anything. Only devices and pipes are ports.
    #[test]
    fn nothing_is_written_into_a_file() {
        let _alone = crate::alone();
        let dir = folder("file");
        let file = dir.join("Song.mid");
        fs::write(&file, b"a song").unwrap();
        let name = file.to_str().unwrap().to_owned();
        let mut chosen = Settings::default();
        (chosen.synths[0], chosen.keyboard) = (Some(name.clone()), Some(name.clone()));
        let (events, inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        let troubles = synths.look_after(&chosen, &present, None, &events);
        let expected = format!("{name} is neither a MIDI device nor a pipe.");
        assert_eq!(troubles, [expected.clone(), expected]);
        synths.play(&name, &note(&[0x90, 60, 100]));
        drop(synths);
        assert_eq!(fs::read(&file).unwrap(), b"a song");
        assert!(inbox.try_recv().is_err(), "and nothing is read from it as if it were played");
        fs::remove_dir_all(&dir).unwrap();
    }
}
