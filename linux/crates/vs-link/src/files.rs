//! Routing files in the user's data folder, in the Atari's format.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use vs_proto::Routes;

const ENDING: &str = "syx";
const LONGEST: usize = 60;
/// The routing from before the last restore is kept under this name.
const BEFORE_RESTORE: &str = "Before restore";

/// Saved routings by name.
pub struct RouteFiles {
    folder: PathBuf,
}

impl RouteFiles {
    /// In `VS_STUDIO_DATA_DIR`, or where the desktop keeps data.
    pub fn open() -> Result<Self, String> {
        let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let data = var("VS_STUDIO_DATA_DIR")
            .or_else(|| var("XDG_DATA_HOME").map(|p| p.join("vs-studio")))
            .or_else(|| var("HOME").map(|p| p.join(".local/share/vs-studio")))
            .ok_or("HOME is not set, so there is no place for routing files.")?;
        Ok(Self::at(data.join("routing")))
    }

    pub fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        let bad = |c: char| c.is_control() || c == '/';
        if name.trim() != name || name.is_empty() || name.starts_with('.') || name.contains(bad) {
            return Err(format!("\"{name}\" cannot be the name of a file."));
        }
        if name.len() > LONGEST {
            return Err(format!("The name is longer than {LONGEST} bytes."));
        }
        Ok(self.folder.join(format!("{name}.{ENDING}")))
    }

    /// All names, in order.
    pub fn names(&self) -> Result<Vec<String>, String> {
        let entries = match fs::read_dir(&self.folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.map_err(|e| told(&self.folder, &e))?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| told(&self.folder, &e))?.path();
            let name = path.file_stem().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.'));
            if let Some(name) = name.filter(|_| path.extension().is_some_and(|e| e == ENDING)) {
                names.push(name.to_owned());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    }

    /// Writes a new file first and keeps the one it replaces as `NAME.bak`.
    pub fn save(&self, name: &str, routes: &Routes, device: u8) -> Result<PathBuf, String> {
        let path = self.path(name)?;
        fs::create_dir_all(&self.folder).map_err(|e| told(&self.folder, &e))?;
        let new = self.folder.join(format!(".{name}.{}.new", std::process::id()));
        let write = || {
            let mut file = File::create(&new)?;
            file.write_all(&routes.to_file(device))?;
            file.sync_all()?;
            let spare = path.with_extension("bak.new");
            // Left behind when the computer stopped between the next two steps.
            match fs::remove_file(&spare) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            match fs::hard_link(&path, &spare) {
                Ok(()) => fs::rename(&spare, path.with_extension("bak"))?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            fs::rename(&new, &path)
        };
        write().map_err(|e| {
            // The error that matters is the one before this.
            let _ = fs::remove_file(&new);
            told(&path, &e)
        })?;
        Ok(path)
    }

    /// Keeps the routing from before a restore under a name of its own, and
    /// returns that. None of them is ever replaced, so a restore that failed
    /// and is tried again does not cost the routing from before the first try.
    pub fn save_before_restore(&self, routes: &Routes, device: u8) -> Result<String, String> {
        let mut last = 0;
        for name in self.names()? {
            let number = name.strip_prefix(BEFORE_RESTORE).and_then(|n| n.trim_start().parse::<u32>().ok());
            let Some(number) = number else { continue };
            last = last.max(number);
            if self.load(&name).as_ref() == Ok(routes) {
                return Ok(name);
            }
        }
        let name = format!("{BEFORE_RESTORE} {}", last + 1);
        self.save(&name, routes, device)?;
        Ok(name)
    }

    pub fn load(&self, name: &str) -> Result<Routes, String> {
        Self::read(&self.path(name)?)
    }

    /// Reads a file from anywhere, such as one from the Atari's disk.
    pub fn read(path: &Path) -> Result<Routes, String> {
        let mut bytes = Vec::new();
        // One byte more than a routing file has, so that a longer one shows.
        let limit = Routes::default().to_file(0).len() as u64 + 1;
        File::open(path)
            .and_then(|file| file.take(limit).read_to_end(&mut bytes))
            .map_err(|e| told(path, &e))?;
        Routes::from_file(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn told(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}
