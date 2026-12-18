//! The connection between VS Studio and the recorder.
//!
//! [`Link`] owns the MIDI port and an [`Engine`](vs_engine::Engine) on one
//! thread, and serves a Unix socket. [`Client`] uses the socket of a running
//! `Link`, so several programs can share one recorder.

mod client;
mod error;
mod port;
mod server;
mod worker;

pub use client::Client;
pub use error::{LinkError, SendError};
pub use port::{PortInfo, Target, ports};
pub use worker::{Link, Options};

use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use vs_engine::{Command, State};

/// What a window or command line needs from either kind of connection.
pub trait Desk: Send + Sync {
    fn state(&self) -> Arc<State>;
    fn send(&self, command: Command) -> Result<(), SendError>;
}

/// Directory of the lock and the socket.
pub fn runtime_dir() -> Result<PathBuf, LinkError> {
    if let Some(dir) = std::env::var_os("VS_STUDIO_RUNTIME_DIR") {
        return Ok(dir.into());
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").ok_or(LinkError::NoRuntimeDir)?;
    Ok(PathBuf::from(base).join("vs-studio"))
}

const SOCKET: &str = "control.sock";
const LOCK: &str = "lock";
/// Longest request line. Commands are well under a hundred bytes.
const LINE_LIMIT: u64 = 4096;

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
    Ok,
    State(Box<State>),
    Refused(vs_engine::Refusal),
    Error(String),
}
