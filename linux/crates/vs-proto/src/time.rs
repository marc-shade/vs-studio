use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timecode {
    /// MIDI rate code: 0 = 24, 1 = 25, 2 = 30 drop-frame, 3 = 30 frames a second.
    pub rate: u8,
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
}

impl Timecode {
    /// `None` when a field is outside what the frame rate allows.
    pub fn new(rate: u8, hours: u8, minutes: u8, seconds: u8, frames: u8) -> Option<Self> {
        let limit = match rate {
            0 => 24,
            1 => 25,
            2 | 3 => 30,
            _ => return None,
        };
        (hours < 24 && minutes < 60 && seconds < 60 && frames < limit).then_some(Self {
            rate,
            hours,
            minutes,
            seconds,
            frames,
        })
    }
}

impl fmt::Display for Timecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            hours,
            minutes,
            seconds,
            frames,
            ..
        } = self;
        write!(f, "{hours:02}:{minutes:02}:{seconds:02}:{frames:02}")
    }
}

/// Assembles quarter-frame messages, which arrive in either direction.
#[derive(Clone, Debug, Default)]
pub struct Mtc {
    nibbles: [u8; 8],
    last: Option<u8>,
    forward: Option<bool>,
    count: u8,
}

impl Mtc {
    pub fn piece(&mut self, value: u8) -> Option<Timecode> {
        let n = (value >> 4) & 7;
        if let Some(last) = self.last {
            let step = match n {
                _ if n == (last + 1) & 7 => Some(true),
                _ if n == (last + 7) & 7 => Some(false),
                _ => None,
            };
            if step.is_none() || (self.forward.is_some() && step != self.forward) {
                self.count = 0;
            }
            self.forward = step;
        }
        self.last = Some(n);
        self.nibbles[n as usize] = value & 15;
        self.count = (self.count + 1).min(8);
        let complete = matches!((n, self.forward), (7, Some(true)) | (0, Some(false)));
        if self.count < 8 || !complete {
            return None;
        }
        self.count = 0;
        let q = self.nibbles;
        Timecode::new(
            (q[7] >> 1) & 3,
            q[6] + 16 * (q[7] & 1),
            q[4] + 16 * (q[5] & 3),
            q[2] + 16 * (q[3] & 3),
            q[0] + 16 * (q[1] & 1),
        )
    }
}

/// A recorder position: blocks of 16 samples, and the song's sample rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub blocks: u32,
    pub sample_rate: u32,
}

impl Position {
    /// Sample rate for a value of the song register `01 00 0C`.
    pub const fn sample_rate(register: u8) -> Option<u32> {
        match register {
            0 => Some(48_000),
            1 => Some(44_100),
            2 => Some(32_000),
            _ => None,
        }
    }

    pub fn seconds(self) -> f64 {
        f64::from(self.blocks) * 16.0 / f64::from(self.sample_rate)
    }

    /// Reads the four seven-bit digits the recorder uses for a block number.
    pub fn blocks_from(digits: &[u8; 4]) -> u32 {
        digits.iter().fold(0, |n, d| n << 7 | u32::from(*d & 127))
    }
}
