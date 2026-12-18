//! Roland VS-1680 MIDI messages as typed values. No I/O and no clock.
//!
//! The Atari version of VS Studio is the reference: `conformance/expected.json`
//! holds what its C code sends and understands, and the tests here compare.

mod addr;
mod effects;
mod message;
mod mixer;
mod routing;
mod time;

pub use addr::Addr;
pub use effects::{Algorithm, Field, HEADER_LEN, PATCHES, UNIT_LEN, UnitParam};
pub use message::{
    Identity, Incoming, MODEL, Mmc, Parser, Reply, decode, dt1, identity_request, mmc, remote, rq1,
};
pub use mixer::{
    Bus, EQ_MODE, INSERT_DB, INSERT_MODES, InsertPart, Param, SEND_SWITCH, STRIPS, SendPart, Strip,
    TrackStatus, Unit, level_db, meter_db, pan_text,
};
pub use routing::{BUSSES, FileError, Routes, Row};
pub use time::{Mtc, Position, Timecode};
