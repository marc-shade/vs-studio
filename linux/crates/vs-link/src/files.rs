//! Files in the user's data folder, in the Atari's formats.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use vs_engine::{Opened, Song};
use vs_proto::{JoyLoad, JoyMap, Mix, Routes};

const LONGEST: usize = 60;
/// The routing from before the last restore is kept under this name.
const BEFORE_RESTORE: &str = "Before restore";
/// And the mix from before the last recall under this one.
const BEFORE_RECALL: &str = "Before recall";
/// More than the longest song takes.
const SONG_LIMIT: u64 = 4 << 20;
/// The ending of the file that says what a song may do to the recorder's mixer.
const MOVES: &str = "moves";
/// The same from the version before this one, which wrote it only for a "no".
const NO_MOVES: &str = "nomoves";
/// More than such a note takes.
const NOTE_LIMIT: u64 = 400;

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

/// One writer at a time in the folder of a file, from this program and from
/// others, because the steps of a save belong together. The lock is on the
/// folder itself and ends with the handle.
fn lock(path: &Path) -> Result<File, String> {
    let folder = path.parent().ok_or("A file needs a folder.")?;
    fs::create_dir_all(folder).map_err(|e| told(folder, &e))?;
    File::open(folder).and_then(|folder| folder.lock().map(|()| folder)).map_err(|e| told(folder, &e))
}

/// Writes a new file first. Nobody sees a half of it.
fn write(path: &Path, bytes: &[u8], keep_old: bool) -> Result<(), String> {
    let _locked = lock(path)?;
    put(path, bytes, keep_old)
}

/// The same for whoever holds the folder's lock.
fn put(path: &Path, bytes: &[u8], keep_old: bool) -> Result<(), String> {
    let folder = path.parent().ok_or("A file needs a folder.")?;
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
        match keep_old.then(|| fs::hard_link(path, &spare)) {
            None => {}
            Some(Ok(())) => fs::rename(&spare, path.with_extension("bak"))?,
            Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => {}
            Some(Err(e)) => return Err(e),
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

/// What the inputs of a gamepad do: the Atari's `JOYMAP.CFG`.
pub struct JoyFile(PathBuf);

impl JoyFile {
    /// In `VS_STUDIO_CONFIG_DIR`, or where the desktop keeps settings.
    pub fn open() -> Result<Self, String> {
        let folder = place("VS_STUDIO_CONFIG_DIR", "XDG_CONFIG_HOME", ".config")
            .ok_or("HOME is not set, so there is no place for settings.")?;
        Ok(Self(folder.join("joymap.cfg")))
    }

    pub fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn kept(&self) -> PathBuf {
        self.0.with_extension("bak")
    }

    /// The map to start with, and where it is from. A file that is there and
    /// cannot be read counts as one that is no map. The files may be those of
    /// the Atari's disk, `JOYMAP.CFG` and `JOYMAP.BAK`.
    pub fn load(&self) -> (JoyMap, JoyLoad) {
        let bytes = |path: PathBuf| match read(&path, JoyMap::LONGEST as u64) {
            Ok(bytes) => Some(bytes),
            Err(_) if !path.exists() => None,
            Err(_) => Some(Vec::new()),
        };
        let (file, kept) = (bytes(spelled(&self.0)), bytes(spelled(&self.kept())));
        JoyMap::load(file.as_deref(), kept.as_deref())
    }

    /// Keeps the file it replaces as `joymap.bak`. Files from the Atari's
    /// disk get this program's spelling first, so that they are the ones
    /// replaced and kept.
    pub fn save(&self, map: &JoyMap) -> Result<(), String> {
        for ours in [self.0.clone(), self.kept()] {
            let theirs = spelled(&ours);
            if theirs != ours {
                fs::rename(&theirs, &ours).map_err(|e| told(&theirs, &e))?;
            }
        }
        replace(&self.0, &map.encode())
    }
}

/// The file as its name is spelled in its folder: one from the Atari's disk
/// has it in capitals. The spelling asked for comes first.
fn spelled(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|name| name.to_str());
    let (Some(name), false) = (name, path.exists()) else { return path.into() };
    let same = |other: &PathBuf| {
        other
            .file_name()
            .and_then(|other| other.to_str())
            .is_some_and(|other| other.eq_ignore_ascii_case(name))
    };
    let folder = path.parent().and_then(|folder| fs::read_dir(folder).ok());
    let mut others: Vec<_> =
        folder.into_iter().flatten().flatten().map(|entry| entry.path()).filter(same).collect();
    others.sort();
    others.into_iter().next().unwrap_or_else(|| path.into())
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

    /// Whether a song of this name is saved.
    pub fn holds(&self, name: &str) -> bool {
        self.0.file(name).is_ok_and(|path| path.exists())
    }

    /// Keeps the file it replaces as `NAME.bak`. `moves` says whether the
    /// song's controllers may move the recorder's mixer when it plays. The
    /// Atari's program reads nothing but notes, controllers and the tempo
    /// from a song, so that is a file of its own beside the song. It names
    /// the song file it is about, and is written first: whatever goes wrong
    /// after it, no other file is taken for one that may move the mixer.
    pub fn save(&self, name: &str, song: &Song, moves: bool) -> Result<PathBuf, String> {
        let path = self.0.file(name)?;
        let bytes = song.to_midi();
        let _locked = lock(&path)?;
        let word = if moves { "on" } else { "off" };
        let note = format!(
            "{word} {:016x}\nWhether the controllers of the song beside this file move the recorder's mixer.\n",
            mark(&bytes)
        );
        put(&path.with_extension(MOVES), note.as_bytes(), false)?;
        put(&path, &bytes, true)?;
        let old = path.with_extension(NO_MOVES);
        fs::remove_file(&old).or_else(not_there).map_err(|e| told(&old, &e))?;
        Ok(path)
    }

    /// A song from the folder, and whether it may move the recorder's mixer:
    /// when it was saved so and is still that file, or when nothing was noted
    /// and VS Studio wrote it, as on the Atari's disk.
    pub fn load(&self, name: &str) -> Result<(Opened, bool), String> {
        let path = self.0.file(name)?;
        let bytes = song_bytes(&path)?;
        let opened = Song::from_midi(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let noted = read(&path.with_extension(MOVES), NOTE_LIMIT);
        let moves = match noted {
            _ if path.with_extension(NO_MOVES).exists() => false,
            Ok(note) => {
                note.split(|b| *b == b'\n').next() == Some(format!("on {:016x}", mark(&bytes)).as_bytes())
            }
            Err(_) if !path.with_extension(MOVES).exists() => opened.own,
            Err(_) => false,
        };
        Ok((opened, moves))
    }

    /// Reads a file from anywhere.
    pub fn read(path: &Path) -> Result<Opened, String> {
        Song::from_midi(&song_bytes(path)?).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn song_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = read(path, SONG_LIMIT)?;
    if bytes.len() as u64 > SONG_LIMIT {
        return Err(format!("{}: The file is too long for a song.", path.display()));
    }
    Ok(bytes)
}

/// Tells one file from another: FNV-1a over its bytes.
fn mark(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3))
}
