//! Files in the user's data folder, in the Atari's formats.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use vs_engine::{Opened, Song};
use vs_proto::Routes;

const LONGEST: usize = 60;
/// The routing from before the last restore is kept under this name.
const BEFORE_RESTORE: &str = "Before restore";
/// More than the longest song takes.
const SONG_LIMIT: u64 = 4 << 20;

/// One folder with one kind of files.
struct Folder {
    path: PathBuf,
    ending: &'static str,
}

impl Folder {
    /// In `VS_STUDIO_DATA_DIR`, or where the desktop keeps data.
    fn open(name: &str, ending: &'static str) -> Result<Self, String> {
        let data = place("VS_STUDIO_DATA_DIR", "XDG_DATA_HOME", ".local/share")
            .ok_or("HOME is not set, so there is no place for files.")?;
        Ok(Self { path: data.join(name), ending })
    }

    fn file(&self, name: &str) -> Result<PathBuf, String> {
        let bad = |c: char| c.is_control() || c == '/';
        if name.trim() != name || name.is_empty() || name.starts_with('.') || name.contains(bad) {
            return Err(format!("\"{name}\" cannot be the name of a file."));
        }
        if name.len() > LONGEST {
            return Err(format!("The name is longer than {LONGEST} bytes."));
        }
        // Files from the Atari's disk have names in capitals.
        let capitals = self.path.join(format!("{name}.{}", self.ending.to_uppercase()));
        Ok(if capitals.exists() { capitals } else { self.path.join(format!("{name}.{}", self.ending)) })
    }

    /// All names, in order.
    fn names(&self) -> Result<Vec<String>, String> {
        let entries = match fs::read_dir(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.map_err(|e| told(&self.path, &e))?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| told(&self.path, &e))?.path();
            let name = path.file_stem().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.'));
            let ours = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(self.ending));
            if let Some(name) = name.filter(|_| ours) {
                names.push(name.to_owned());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        Ok(names)
    }

    fn save(&self, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let path = self.file(name)?;
        replace(&path, bytes)?;
        Ok(path)
    }
}

/// `name` below the folder in one of the two variables or in HOME.
pub(crate) fn place(own: &str, desktop: &str, home: &str) -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    var(own)
        .or_else(|| var(desktop).map(|p| p.join("vs-studio")))
        .or_else(|| var("HOME").map(|p| p.join(home).join("vs-studio")))
}

/// Writes a new file first and keeps the one it replaces as `NAME.bak`.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().ok_or("A file needs a folder.")?;
    fs::create_dir_all(folder).map_err(|e| told(folder, &e))?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let new = folder.join(format!(".{name}.{}.new", std::process::id()));
    let write = || {
        let mut file = File::create(&new)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        let spare = path.with_extension("bak.new");
        // Left behind when the computer stopped between the next two steps.
        match fs::remove_file(&spare) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        match fs::hard_link(path, &spare) {
            Ok(()) => fs::rename(&spare, path.with_extension("bak"))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        fs::rename(&new, path)
    };
    write().map_err(|e| {
        // The error that matters is the one before this.
        let _ = fs::remove_file(&new);
        told(path, &e)
    })
}

/// At most one byte more than `limit`, so that a longer file shows.
fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| told(path, &e))?;
    Ok(bytes)
}

pub(crate) fn told(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// Saved routings by name.
pub struct RouteFiles(Folder);

impl RouteFiles {
    pub fn open() -> Result<Self, String> {
        Folder::open("routing", "syx").map(Self)
    }

    pub fn at(folder: PathBuf) -> Self {
        Self(Folder { path: folder, ending: "syx" })
    }

    pub fn folder(&self) -> &Path {
        &self.0.path
    }

    /// All names, in order.
    pub fn names(&self) -> Result<Vec<String>, String> {
        self.0.names()
    }

    /// Keeps the file it replaces as `NAME.bak`.
    pub fn save(&self, name: &str, routes: &Routes, device: u8) -> Result<PathBuf, String> {
        self.0.save(name, &routes.to_file(device))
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
        Self::read(&self.0.file(name)?)
    }

    /// Reads a file from anywhere, such as one from the Atari's disk.
    pub fn read(path: &Path) -> Result<Routes, String> {
        let bytes = read(path, Routes::default().to_file(0).len() as u64)?;
        Routes::from_file(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Saved songs by name: MIDI files.
pub struct SongFiles(Folder);

impl SongFiles {
    pub fn open() -> Result<Self, String> {
        Folder::open("songs", "mid").map(Self)
    }

    pub fn at(folder: PathBuf) -> Self {
        Self(Folder { path: folder, ending: "mid" })
    }

    pub fn folder(&self) -> &Path {
        &self.0.path
    }

    /// All names, in order.
    pub fn names(&self) -> Result<Vec<String>, String> {
        self.0.names()
    }

    /// Keeps the file it replaces as `NAME.bak`.
    pub fn save(&self, name: &str, song: &Song) -> Result<PathBuf, String> {
        self.0.save(name, &song.to_midi())
    }

    pub fn load(&self, name: &str) -> Result<Opened, String> {
        Self::read(&self.0.file(name)?)
    }

    /// Reads a file from anywhere.
    pub fn read(path: &Path) -> Result<Opened, String> {
        let bytes = read(path, SONG_LIMIT)?;
        if bytes.len() as u64 > SONG_LIMIT {
            return Err(format!("{}: The file is too long for a song.", path.display()));
        }
        Song::from_midi(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}
