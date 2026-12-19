//! The connection between VS Studio and the recorder.
//!
//! [`Link`] owns the MIDI port and an [`Engine`](vs_engine::Engine) on one
//! thread, and serves a Unix socket. [`Client`] uses the socket of a running
//! `Link`, so several programs can share one recorder.

mod client;
mod error;
mod files;
mod port;
mod server;
mod settings;
mod surface;
mod synths;
mod worker;

pub use client::Client;
pub use error::{LinkError, SendError};
pub use files::{JoyFile, MixFiles, RouteFiles, SongFiles};
pub use port::{PortInfo, Target, ports};
pub use settings::settings_file;
pub use worker::{Link, Options};

use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};
use vs_engine::{Command, Song, State};

/// What a window or command line needs from either kind of connection.
pub trait Desk: Send + Sync {
    fn state(&self) -> Arc<State>;
    /// Returns the command's number: see [`State::commands`].
    fn send(&self, command: Command) -> Result<u64, SendError>;
}

/// Directory of the lock and the socket.
pub fn runtime_dir() -> Result<PathBuf, LinkError> {
    if let Some(dir) = std::env::var_os("VS_STUDIO_RUNTIME_DIR") {
        return Ok(dir.into());
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").ok_or(LinkError::NoRuntimeDir)?;
    Ok(PathBuf::from(base).join("vs-studio"))
}

/// The state is sent this often, even when nothing changed.
const HEARTBEAT: Duration = Duration::from_millis(500);
/// How long the other side of the socket may take.
const PATIENCE: Duration = Duration::from_secs(2);
const SOCKET: &str = "control.sock";
const LOCK: &str = "lock";
/// Longest request line: more than a command with the longest song takes.
const LINE_LIMIT: u64 = 8 << 20;

/// One line of JSON to the socket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Request {
    Ask { ask: Question },
    Command(Command),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Question {
    /// The state once.
    State,
    /// The state now and after every change.
    Watch,
}

/// One line of JSON from the socket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Response {
    /// The number of the accepted command.
    Ok(u64),
    State(Box<State>),
    /// The song of the states that follow, which have only its size.
    Song(Arc<Song>),
    Refused(vs_engine::Refusal),
    Error(String),
}

/// A program that is being started holds every open file of this one for a
/// moment. Tests that start one, or that wait for the last end of a pipe to
/// close, run one at a time.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
