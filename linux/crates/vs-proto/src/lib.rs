//! Roland VS-1680 MIDI messages as typed values. No I/O and no clock.
//!
//! The Atari version of VS Studio is the reference: `conformance/expected.json`
//! holds what its C code sends and understands, and the tests here compare.

mod addr;
mod message;
mod mixer;
mod time;

pub use addr::Addr;
pub use message::{
    Identity, Incoming, MODEL, Mmc, Parser, Reply, decode, dt1, identity_request, mmc, remote, rq1,
};
pub use mixer::{Param, STRIPS, Strip, TrackStatus, level_db, meter_db};
pub use time::{Mtc, Position, Timecode};
