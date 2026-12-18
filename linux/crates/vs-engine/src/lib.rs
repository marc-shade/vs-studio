//! What VS Studio knows about the recorder and what it sends next.
//!
//! Nothing here does I/O or reads a clock: bytes and the current time are
//! passed in, and [`Engine::poll`] returns the messages that are due.

mod command;
mod engine;
mod state;

pub use command::{Command, Refusal};
pub use engine::{Engine, audio::WAVE_POINTS};
pub use state::{
    Audio, EditState, EditStatus, EffectState, Link, Motion, Record, State, StripState, Value, Wave,
};
