//! What VS Studio knows about the recorder and what it sends next.
//!
//! Nothing here does I/O or reads a clock: bytes and the current time are
//! passed in, and [`Engine::poll`] returns the messages that are due.

mod command;
mod engine;
mod keys;
mod song;
mod state;

pub use command::{Command, Refusal, SongCommand};
pub use engine::{
    Engine,
    audio::WAVE_POINTS,
    sequencer::Played,
    surface::{COLUMN, Surface, dark, takes_over},
};
pub use keys::Keys;
pub use song::{
    Clip, Event, MAX_BARS, MAX_EVENTS, Note, Opened, Song, SongError, TEMPI, TICKS_PER_BAR, TICKS_PER_BEAT,
    key_name, key_named, place, tick_at,
};
pub use state::{
    Audio, Clock, EditState, EditStatus, EffectState, Link, Motion, Playback, Ports, Record, Session, State,
    StripState, Task, TaskKind, TaskStatus, Value, Wave,
};
