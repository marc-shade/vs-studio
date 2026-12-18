use std::{fmt, io, path::PathBuf};
use vs_engine::Refusal;

#[derive(Debug)]
pub enum LinkError {
    /// Another program holds the recorder through this runtime directory.
    InUse,
    NoRuntimeDir,
    /// The runtime directory belongs to someone else or is open to others.
    Unsafe(PathBuf),
    Io(PathBuf, io::Error),
    Midi(String),
    /// The program that owns the recorder did not let us in.
    Turned(String),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse => f.write_str("VS Studio is already connected to the recorder."),
            Self::NoRuntimeDir => {
                f.write_str("XDG_RUNTIME_DIR is not set, so there is no place for the control socket.")
            }
            Self::Unsafe(path) => write!(f, "{} must be a folder that only you can open.", path.display()),
            Self::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Self::Turned(why) => write!(f, "VS Studio did not accept the connection: {why}"),
            Self::Midi(error) => write!(f, "MIDI is not available: {error}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Why a command did not go out.
#[derive(Debug)]
pub enum SendError {
    Refused(Refusal),
    /// The program that owns the recorder went away.
    Disconnected(String),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Disconnected(why) => write!(f, "The connection to VS Studio ended: {why}"),
        }
    }
}

impl std::error::Error for SendError {}

impl From<Refusal> for SendError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
