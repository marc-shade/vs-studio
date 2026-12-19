//! The recorder's own MIDI settings, its song's title and the mix file.

use crate::{Addr, dt1};
use serde::{Deserialize, Serialize};
use std::fmt;

/// One of the MIDI settings the recorder reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setup {
    DeviceId,
    Thru,
    SysexRx,
    SysexTx,
    MixerControl,
    Mmc,
    Sync,
}

impl Setup {
    pub const ALL: [Self; 7] =
        [Self::DeviceId, Self::Thru, Self::SysexRx, Self::SysexTx, Self::MixerControl, Self::Mmc, Self::Sync];
    /// What to read to get them all: where from and how many.
    pub const READS: [(Addr, u16); 4] = [
        (Addr::new(0, 0, 0x13), 4),
        (Addr::new(0, 0, 0x1D), 1),
        (Addr::new(0, 6, 0x4A), 1),
        (Addr::new(0, 0, 0x20), 1),
    ];

    pub const fn addr(self) -> Addr {
        match self {
            Self::DeviceId => Addr::new(0, 0, 0x13),
            Self::Thru => Addr::new(0, 0, 0x14),
            Self::SysexRx => Addr::new(0, 0, 0x15),
            Self::SysexTx => Addr::new(0, 0, 0x16),
            Self::MixerControl => Addr::new(0, 0, 0x1D),
            Self::Mmc => Addr::new(0, 6, 0x4A),
            Self::Sync => Addr::new(0, 0, 0x20),
        }
    }

    /// A larger value is not one of this setting.
    pub const fn maximum(self) -> u8 {
        match self {
            Self::DeviceId => 31,
            Self::Thru | Self::SysexRx | Self::SysexTx => 1,
            Self::MixerControl | Self::Mmc => 2,
            Self::Sync => 3,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::DeviceId => "Device ID",
            Self::Thru => "MIDI OUT/THRU",
            Self::SysexRx => "SysEx receive",
            Self::SysexTx => "SysEx transmit",
            Self::MixerControl => "Mixer control",
            Self::Mmc => "MMC mode",
            Self::Sync => "Sync generator",
        }
    }

    pub fn locate(addr: Addr) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.addr() == addr)
    }

    /// The value as the recorder's own display words it.
    pub fn text(self, value: u8) -> String {
        let options: &[&str] = match self {
            Self::DeviceId => return (u16::from(value) + 1).to_string(),
            Self::Thru => &["Out", "Thru"],
            Self::SysexRx | Self::SysexTx => &["Off", "On"],
            Self::MixerControl => &["Off", "C.C.", "Excl"],
            Self::Mmc => &["Off", "Master", "Slave"],
            Self::Sync => &["Off", "MTC", "MIDIclk", "SyncTr"],
        };
        options.get(usize::from(value)).map_or_else(|| value.to_string(), |text| (*text).into())
    }
}

/// What the recorder can send for a sequencer to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncGen {
    Mtc = 1,
    Clock = 2,
}

impl fmt::Display for SyncGen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mtc => "MTC",
            Self::Clock => "MIDI clock",
        })
    }
}

/// The title of the song that is open on the recorder.
pub const SONG_TITLE: Addr = Addr::new(1, 0, 0);
pub const TITLE_LEN: usize = 12;
/// How many songs its disk has, in two bytes.
pub const SONG_COUNT: Addr = Addr::new(1, 0, 0x22);
pub const MAX_SONGS: u16 = 200;

/// A title as the recorder stores it. None for one it cannot hold.
pub fn title_bytes(title: &str) -> Option<[u8; TITLE_LEN]> {
    let printable = title.bytes().all(|c| (0x20..0x7F).contains(&c));
    if title.trim_end().is_empty() || title.len() > TITLE_LEN || !printable {
        return None;
    }
    let mut bytes = [b' '; TITLE_LEN];
    bytes[..title.len()].copy_from_slice(title.as_bytes());
    Some(bytes)
}

/// The number of songs from its two bytes, if it is one the recorder can have.
pub fn song_count(bytes: [u8; 2]) -> Option<u16> {
    let count = u16::from(bytes[0]) * 128 + u16::from(bytes[1]);
    (1..=MAX_SONGS).contains(&count).then_some(count)
}

/// Faders and pans of the 16 tracks, as in the Atari's `VSMIX.SYX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mix {
    pub levels: [u8; 16],
    pub pans: [u8; 16],
}

/// Why a mix file is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixError {
    Length(usize),
    /// Saved from a recorder with this Device ID, counted from 0.
    OtherDevice(u8),
    Damaged,
    Value,
}

impl fmt::Display for MixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(len) => write!(f, "it has {len} bytes, not {}", Mix::FILE_LEN),
            Self::OtherDevice(id) => {
                write!(f, "it was saved from a recorder with Device ID {}", u16::from(*id) + 1)
            }
            Self::Damaged => f.write_str("its messages or checksums are not those of a mix"),
            Self::Value => f.write_str("it holds a level or pan the recorder does not have"),
        }
    }
}

impl std::error::Error for MixError {}

impl Mix {
    pub const LEVELS: Addr = Addr::new(2, 6, 0x20);
    pub const PANS: Addr = Addr::new(2, 6, 0x60);
    pub const FILE_LEN: usize = 54;

    /// Levels go from 0 to 127, pans from 1 to 127.
    pub fn is_valid(&self) -> bool {
        self.levels.iter().all(|v| *v <= 127) && self.pans.iter().all(|v| (1..=127).contains(v))
    }

    /// The two messages that set it on the recorder.
    pub fn messages(&self, device: u8) -> [Vec<u8>; 2] {
        [dt1(device, Self::LEVELS, &self.levels), dt1(device, Self::PANS, &self.pans)]
    }

    /// The file: both messages, one after the other.
    pub fn encode(&self, device: u8) -> Vec<u8> {
        self.messages(device).concat()
    }

    pub fn decode(bytes: &[u8], device: u8) -> Result<Self, MixError> {
        if bytes.len() != Self::FILE_LEN {
            return Err(MixError::Length(bytes.len()));
        }
        let (first, second) = bytes.split_at(Self::FILE_LEN / 2);
        let mix = Self { levels: row(first)?, pans: row(second)? };
        if !mix.is_valid() {
            return Err(MixError::Value);
        }
        // A file is what `encode` writes, for the recorder it was saved from.
        if mix.encode(device) == bytes {
            return Ok(mix);
        }
        let from = first[2];
        Err(if from < 0x80 && mix.encode(from) == bytes {
            MixError::OtherDevice(from)
        } else {
            MixError::Damaged
        })
    }
}

/// The 16 values of one message of the file.
fn row(message: &[u8]) -> Result<[u8; 16], MixError> {
    let values: [u8; 16] = message[9..25].try_into().expect("16 of 27 bytes");
    if values.iter().any(|v| *v > 127) {
        return Err(MixError::Value);
    }
    Ok(values)
}
