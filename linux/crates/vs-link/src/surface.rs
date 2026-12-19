//! The port of the mixer whose faders move the recorder's.

use crate::{
    port::{Input, Output, Source, is_pipe},
    synths::Present,
    worker::Event,
};
use std::sync::mpsc::Sender;
use vs_engine::dark;

struct Open {
    name: String,
    input: Input,
    /// None for one that only sends.
    lamps: Option<Output>,
}

impl Open {
    fn new(
        name: &str,
        present: &Present,
        generation: u64,
        events: Sender<Event>,
        lamps: Option<Output>,
    ) -> Result<Self, String> {
        let input = Input::open(name, &present.inputs, Source::Surface, generation, events)?;
        Ok(Self { name: name.into(), input, lamps })
    }
}

impl Drop for Open {
    /// The mixer keeps its lamps lit when nobody is there any more.
    fn drop(&mut self) {
        if let Some(lamps) = &mut self.lamps {
            // An unplugged one has none left to put out.
            let _ = dark().iter().try_for_each(|message| lamps.send(message));
        }
    }
}

#[derive(Default)]
pub(crate) struct Surface {
    open: Option<Open>,
    /// Counts every opening and closing, and tells the bytes of one from
    /// those of one before.
    generation: u64,
}

impl Surface {
    /// Opens what is chosen and plugged in, and closes what is not. Returns
    /// why the choice cannot be used now. `recorder` is open already, as the
    /// port of that name.
    pub fn look_after(
        &mut self,
        chosen: Option<&str>,
        present: &Present,
        recorder: Option<&str>,
        events: &Sender<Event>,
    ) -> Option<String> {
        let taken = chosen.is_some() && chosen == recorder;
        let same = |open: &Open| {
            chosen == Some(&open.name)
                && !taken
                && open.input.is_present(&present.inputs)
                && open.lamps.as_ref().is_none_or(|lamps| lamps.is_present(&present.outputs))
        };
        if self.open.as_ref().is_some_and(|open| !same(open)) {
            self.close();
        }
        let name = chosen.filter(|_| self.open.is_none())?;
        if taken {
            return Some(format!("{name} is used for the recorder, so its faders do nothing."));
        }
        // What is written into a pipe comes back from it, as if it were played.
        let path = name.starts_with('/');
        let has_lamps = if path { !is_pipe(name) } else { present.outputs.iter().any(|p| p.name == name) };
        let lamps = has_lamps.then(|| Output::open(name, &present.outputs)).transpose();
        match lamps.and_then(|lamps| Open::new(name, present, self.generation + 1, events.clone(), lamps)) {
            Ok(open) => {
                self.generation += 1;
                self.open = Some(open);
                None
            }
            Err(why) => Some(why),
        }
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        self.open = None;
        self.generation += 1;
    }

    /// A pipe as a mixer whose lamps are another pipe.
    #[cfg(test)]
    pub fn with_lamps(name: &str, lamps: &str, events: &Sender<Event>) -> Self {
        let present = Present::default();
        let lamps = Output::open(lamps, &present.outputs).unwrap();
        let open = Open::new(name, &present, 1, events.clone(), Some(lamps)).unwrap();
        Self { open: Some(open), generation: 1 }
    }

    /// Says whether the mixer took what its lamps are to show.
    pub fn light(&mut self, messages: &[[u8; 3]]) -> bool {
        let Some(lamps) = self.open.as_mut().and_then(|open| open.lamps.as_mut()) else { return true };
        messages.iter().all(|message| lamps.send(message).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
        process::Command,
        sync::mpsc::{self, Receiver},
        time::{Duration, Instant},
    };

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vs-surface-unit-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A pipe and its other end, which does not wait for bytes.
    fn pipe(dir: &Path, name: &str) -> (String, File) {
        let path = dir.join(name);
        assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
        let path = path.to_str().unwrap().to_owned();
        let end = OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(&path).unwrap();
        (path, end)
    }

    fn next(inbox: &Receiver<Event>) -> Option<(u64, Vec<u8>)> {
        let end = Instant::now() + Duration::from_secs(2);
        while let Ok(event) = inbox.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if let Event::Heard(Source::Surface, generation, bytes) = event {
                return Some((generation, bytes));
            }
        }
        None
    }

    #[test]
    fn its_lamps_go_out_when_it_is_closed() {
        let _alone = crate::alone();
        let dir = folder("lamps");
        let ((name, _end), (out, mut at_lamps)) = (pipe(&dir, "mixer"), pipe(&dir, "lamps"));
        let (events, _inbox) = mpsc::channel();
        let (mut surface, present) = (Surface::default(), Present::default());
        let lamps = Output::open(&out, &present.outputs).unwrap();
        surface.open = Some(Open::new(&name, &present, 1, events.clone(), Some(lamps)).unwrap());
        assert!(surface.light(&[[0x90, 1, 127], [0x90, 25, 127]]));
        let mut heard = [0; 256];
        assert_eq!(at_lamps.read(&mut heard).unwrap(), 6);
        assert_eq!(heard[..6], [0x90, 1, 127, 0x90, 25, 127]);
        assert_eq!(surface.look_after(Some(&name), &present, None, &events), None);
        assert!(at_lamps.read(&mut heard).is_err(), "it is the same one, so nothing is said");
        assert_eq!(surface.look_after(None, &present, None, &events), None);
        assert!(!surface.is_open());
        assert_eq!(at_lamps.read(&mut heard).unwrap(), 54);
        assert_eq!(heard[..54], dark().concat());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pipe_is_read_and_gets_no_lamps() {
        let _alone = crate::alone();
        let dir = folder("pipe");
        let (name, mut end) = pipe(&dir, "mixer");
        let (events, inbox) = mpsc::channel();
        let (mut surface, present) = (Surface::default(), Present::default());
        assert_eq!(surface.look_after(Some(&name), &present, None, &events), None);
        assert!(surface.is_open() && surface.light(&[[0x90, 1, 127]]));
        end.write_all(&[0xB0, 19, 64]).unwrap();
        // The lamp would come first, and work as a press.
        assert_eq!(next(&inbox), Some((surface.generation(), vec![0xB0, 19, 64])));

        // The recorder is found at that port.
        let before = surface.generation();
        let why = surface.look_after(Some(&name), &present, Some(&name), &events);
        assert_eq!(why, Some(format!("{name} is used for the recorder, so its faders do nothing.")));
        assert!(!surface.is_open() && surface.generation() != before);
        // And elsewhere after all.
        assert_eq!(surface.look_after(Some(&name), &present, Some("other"), &events), None);
        assert!(surface.is_open());
        let gone = dir.join("gone").to_str().unwrap().to_owned();
        assert!(
            surface.look_after(Some(&gone), &present, None, &events).unwrap().contains("cannot be opened")
        );
        assert!(!surface.is_open());
        fs::remove_dir_all(&dir).unwrap();
    }
}
