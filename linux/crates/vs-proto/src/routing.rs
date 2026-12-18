//! Which strip feeds which of the 16 busses, and the Atari's file for it.

use crate::{Addr, Param, STRIPS, Strip, dt1};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const BUSSES: usize = 16;

/// All 416 routing switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Routes(
    /// One number for each bus. Bit 0 is track 1, bit 16 is input 1.
    [u32; BUSSES],
);

/// The strips of one bus that the recorder keeps side by side: 16 tracks or
/// 10 inputs. There are 32: first the tracks of every bus, then the inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row(u8);

impl Row {
    pub const COUNT: u8 = 2 * BUSSES as u8;

    pub fn all() -> impl Iterator<Item = Self> {
        (0..Self::COUNT).map(Self)
    }

    pub const fn nth(n: u8) -> Option<Self> {
        if n < Self::COUNT { Some(Self(n)) } else { None }
    }

    /// Counted from 0.
    pub const fn bus(self) -> u8 {
        self.0 % BUSSES as u8
    }

    pub fn strips(self) -> impl Iterator<Item = Strip> {
        let inputs = self.0 >= BUSSES as u8;
        (0..self.len() as u8).map(move |n| if inputs { Strip::Input(n) } else { Strip::Track(n) })
    }

    pub const fn len(self) -> u16 {
        if self.0 < BUSSES as u8 { 16 } else { 10 }
    }

    pub const fn is_empty(self) -> bool {
        false
    }

    pub const fn addr(self) -> Addr {
        Addr::new(2, 7, 0x20).offset(16 * self.0 as u16)
    }
}

impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.len() == 16 { "tracks" } else { "inputs" };
        write!(f, "the {kind} of bus {}", self.bus() + 1)
    }
}

impl Routes {
    /// Takes every switch from `on`, or stops at the first that is not known.
    pub fn read(on: impl Fn(Strip, Param) -> Option<bool>) -> Option<Self> {
        let mut routes = Self::default();
        for bus in 0..BUSSES as u8 {
            for strip in Strip::all() {
                routes.set(bus, strip, on(strip, Param::Route(bus))?);
            }
        }
        Some(routes)
    }

    pub fn get(&self, bus: u8, strip: Strip) -> bool {
        self.0[usize::from(bus)] >> strip.index() & 1 == 1
    }

    pub fn set(&mut self, bus: u8, strip: Strip, on: bool) {
        let bit = 1 << strip.index();
        let word = &mut self.0[usize::from(bus)];
        *word = if on { *word | bit } else { *word & !bit };
    }

    /// No switch beyond the last strip.
    pub fn is_valid(&self) -> bool {
        self.0.iter().all(|word| word >> STRIPS == 0)
    }

    /// The bytes of one row, as the recorder keeps them.
    pub fn row(&self, row: Row) -> Vec<u8> {
        row.strips().map(|strip| self.get(row.bus(), strip).into()).collect()
    }

    /// The file the Atari writes: one message for each row.
    pub fn to_file(&self, device: u8) -> Vec<u8> {
        Row::all().flat_map(|row| dt1(device, row.addr(), &self.row(row))).collect()
    }

    /// Reads such a file. One made with another Device ID is fine, as long as
    /// all its messages carry the same.
    pub fn from_file(bytes: &[u8]) -> Result<Self, FileError> {
        let mut routes = Self::default();
        let mut rest = bytes;
        let device = *bytes.get(2).ok_or(FileError::Incomplete)?;
        for row in Row::all() {
            let len = usize::from(row.len());
            let (message, after) = rest.split_at_checked(len + 11).ok_or(FileError::Incomplete)?;
            let data = &message[9..9 + len];
            if data.iter().any(|v| *v > 1) || device > 127 || message != dt1(device, row.addr(), data) {
                return Err(FileError::Damaged(row));
            }
            for (strip, value) in row.strips().zip(data) {
                routes.set(row.bus(), strip, *value == 1);
            }
            rest = after;
        }
        if rest.is_empty() { Ok(routes) } else { Err(FileError::TooLong) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    Incomplete,
    TooLong,
    Damaged(Row),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Incomplete => f.write_str("This is not a complete routing file."),
            Self::TooLong => f.write_str("This is not a routing file: it goes on after the last bus."),
            Self::Damaged(row) => {
                write!(f, "This is not a routing file, or bus {} is damaged.", row.bus() + 1)
            }
        }
    }
}

impl std::error::Error for FileError {}
