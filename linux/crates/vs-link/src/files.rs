//! Files in the user's data folder, in the Atari's formats.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use vs_engine::{Opened, Song};
use vs_proto::{Mix, Routes};

const LONGEST: usize = 60;
/// The routing from before the last restore is kept under this name.
const BEFORE_RESTORE: &str = "Before restore";
/// And the mix from before the last recall under this one.
const BEFORE_RECALL: &str = "Before recall";
/// More than the longest song takes.
const SONG_LIMIT: u64 = 4 << 20;
/// The ending of the file that says a song leaves the mixer alone.
const NO_MOVES: &str = "nomoves";

fn not_there(error: io::Error) -> io::Result<()> {
    if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
}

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
        // Files from the Atari's disk have their ending in capitals, and
        // those of other programs in any case.
        let capitals = self.path.join(format!("{name}.{}", self.ending.to_uppercase()));
        let plain = self.path.join(format!("{name}.{}", self.ending));
        if capitals.exists() || plain.exists() {
            return Ok(if capitals.exists() { capitals } else { plain });
        }
        let same = |path: &PathBuf| {
            path.file_stem().and_then(|stem| stem.to_str()) == Some(name)
                && path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case(self.ending))
        };
        let files = fs::read_dir(&self.path).into_iter().flatten().flatten().map(|entry| entry.path());
        let mut others: Vec<_> = files.filter(same).collect();
        others.sort();
        Ok(others.into_iter().next().unwrap_or(plain))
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
    write(path, bytes, true)
}

/// Writes a new file first. Nobody sees a half of it.
fn write(path: &Path, bytes: &[u8], keep_old: bool) -> Result<(), String> {
    let folder = path.parent().ok_or("A file needs a folder.")?;
    fs::create_dir_all(folder).map_err(|e| told(folder, &e))?;
    // The steps below belong together, so one writer at a time in a folder,
    // from this program and from others. The lock is on the folder itself
    // and ends with this handle.
    let locked = File::open(folder).and_then(|folder| folder.lock().map(|()| folder));
    let _locked = locked.map_err(|e| told(folder, &e))?;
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
            _ if !keep_old => {}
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

/// Saved mixes by name: levels and pans of the 16 tracks, each file as the
/// Atari's `VSMIX.SYX`.
pub struct MixFiles(Folder);

impl MixFiles {
    pub fn open() -> Result<Self, String> {
        Folder::open("mixes", "syx").map(Self)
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
    pub fn save(&self, name: &str, mix: &Mix, device: u8) -> Result<PathBuf, String> {
        self.0.save(name, &mix.encode(device))
    }

    /// Keeps the mix from before a recall under a name of its own, and returns
    /// that. None of them is ever replaced.
    pub fn save_before_recall(&self, mix: &Mix, device: u8) -> Result<String, String> {
        let mut last = 0;
        for name in self.names()? {
            let number = name.strip_prefix(BEFORE_RECALL).and_then(|n| n.trim_start().parse::<u32>().ok());
            let Some(number) = number else { continue };
            last = last.max(number);
            if self.load(&name, device).as_ref() == Ok(mix) {
                return Ok(name);
            }
        }
        let name = format!("{BEFORE_RECALL} {}", last + 1);
        self.save(&name, mix, device)?;
        Ok(name)
    }

    /// A mix saved from the recorder with this Device ID. One of another
    /// recorder is not used.
    pub fn load(&self, name: &str, device: u8) -> Result<Mix, String> {
        Self::read(&self.0.file(name)?, device)
    }

    /// Reads a file from anywhere, such as the `VSMIX.SYX` of the Atari's disk.
    pub fn read(path: &Path, device: u8) -> Result<Mix, String> {
        let bytes = read(path, Mix::FILE_LEN as u64)?;
        Mix::decode(&bytes, device).map_err(|e| format!("{}: {e}.", path.display()))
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

    /// Keeps the file it replaces as `NAME.bak`. `moves` says whether the
    /// song's controllers may move the recorder's mixer when it plays. The
    /// Atari's program reads nothing but notes, controllers and the tempo
    /// from a song, so a "no" is a file of its own beside the song.
    pub fn save(&self, name: &str, song: &Song, moves: bool) -> Result<PathBuf, String> {
        let path = self.0.save(name, &song.to_midi())?;
        let note = path.with_extension(NO_MOVES);
        if !moves {
            write(&note, b"The controllers of this song do not move the recorder's mixer.\n", false)?;
        } else if let Err(e) = fs::remove_file(&note).or_else(not_there) {
            return Err(told(&note, &e));
        }
        Ok(path)
    }

    /// Whether a song from the folder may move the recorder's mixer: one
    /// that VS Studio wrote (`own`), unless it was saved with a "no".
    pub fn mixer_moves(&self, name: &str, own: bool) -> bool {
        own && self.0.file(name).is_ok_and(|path| !path.with_extension(NO_MOVES).exists())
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
