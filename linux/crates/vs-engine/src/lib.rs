//! What VS Studio knows about the recorder and what it sends next.
//!
//! Nothing here does I/O or reads a clock: bytes and the current time are
//! passed in, and [`Engine::poll`] returns the messages that are due.

mod command;
mod engine;
mod state;

pub use command::{Command, Refusal};
pub use engine::Engine;
pub use state::{EffectState, Link, Motion, Record, State, StripState, Value};
