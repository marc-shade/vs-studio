//! Which MIDI ports belong to the keyboard, the mixer and the synthesizers.

use crate::files::{place, replace, told};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

/// What the user chose, kept between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub keyboard: Option<String>,
    pub surface: Option<String>,
    /// For MIDI channels 1 to 16.
    pub synths: [Option<String>; 16],
}

/// In `VS_STUDIO_CONFIG_DIR`, or where the desktop keeps settings.
pub fn settings_file() -> Option<PathBuf> {
    place("VS_STUDIO_CONFIG_DIR", "XDG_CONFIG_HOME", ".config").map(|p| p.join("settings.json"))
}

impl Settings {
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.synths.iter().chain([&self.keyboard]).flatten()
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("The settings in {} cannot be read: {e}.", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(told(path, &e)),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        replace(path, text.as_bytes())
    }
}

/// Writes settings on a thread of its own, because waiting for the disk would
/// hold up the notes.
pub(crate) struct Keeper {
    newest: Option<Sender<Settings>>,
    writer: Option<JoinHandle<()>>,
}

impl Keeper {
    /// `told` hears after every attempt why it failed, if it did.
    pub fn start(path: PathBuf, told: impl Fn(Option<String>) + Send + 'static) -> io::Result<Self> {
        let (newest, settings) = mpsc::channel::<Settings>();
        let writer = thread::Builder::new().name("vs-settings".into()).spawn(move || {
            while let Ok(next) = settings.recv() {
                let last = settings.try_iter().last().unwrap_or(next);
                told(last.save(&path).err());
            }
        })?;
        Ok(Self { newest: Some(newest), writer: Some(writer) })
    }

    pub fn keep(&self, settings: &Settings) {
        if let Some(newest) = &self.newest {
            // The writer ends only after us.
            let _ = newest.send(settings.clone());
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.newest = None;
        if let Some(writer) = self.writer.take() {
            // A panic there was already printed by the panic handler.
            let _ = writer.join();
        }
    }
}
