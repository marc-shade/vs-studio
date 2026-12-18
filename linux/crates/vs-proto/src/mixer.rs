use crate::Addr;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// 16 tracks followed by 10 inputs.
pub const STRIPS: usize = 26;

/// A mixer strip. Numbers start at 0 here and at 1 in text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Strip {
    Track(u8),
    Input(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    Level,
    Pan,
    /// Track status register. Inputs have none.
    Status,
    Mute,
    Solo,
    Phase,
    FaderGroup,
}

impl Param {
    pub const ALL: [Self; 7] = [
        Self::Level,
        Self::Pan,
        Self::Status,
        Self::Mute,
        Self::Solo,
        Self::Phase,
        Self::FaderGroup,
    ];

    /// Register of track 1. Tracks follow one by one, then inputs from +16.
    const fn base(self) -> Addr {
        match self {
            Self::Level => Addr::new(2, 6, 0x20),
            Self::Pan => Addr::new(2, 6, 0x60),
            Self::Status => Addr::new(2, 0, 0x00),
            Self::Mute => Addr::new(2, 15, 0x40),
            Self::Solo => Addr::new(2, 15, 0x20),
            Self::Phase => Addr::new(2, 0, 0x60),
            Self::FaderGroup => Addr::new(2, 17, 0x40),
        }
    }

    /// Legal values. Status is read here and changed through [`TrackStatus`].
    pub const fn range(self) -> std::ops::RangeInclusive<u8> {
        match self {
            Self::Level => 0..=127,
            Self::Pan => 1..=127,
            Self::Status => 0..=0x41,
            Self::Mute | Self::Solo | Self::Phase => 0..=1,
            Self::FaderGroup => 0..=8,
        }
    }
}

impl Strip {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..16).map(Self::Track).chain((0..10).map(Self::Input))
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Track(n) => n as usize,
            Self::Input(n) => 16 + n as usize,
        }
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0..16 => Some(Self::Track(index as u8)),
            16..STRIPS => Some(Self::Input(index as u8 - 16)),
            _ => None,
        }
    }

    /// Register holding this parameter.
    pub fn address(self, param: Param) -> Option<Addr> {
        if matches!((self, param), (Self::Input(_), Param::Status)) {
            return None;
        }
        Some(param.base().offset(self.index() as u16))
    }

    /// Which strip parameter a register holds.
    pub fn locate(addr: Addr) -> Option<(Self, Param)> {
        Param::ALL.into_iter().find_map(|param| {
            let strip = Self::from_index(addr.distance(param.base())? as usize)?;
            strip.address(param).map(|_| (strip, param))
        })
    }

    /// MIDI channel and controller, for the parameters the recorder takes as CC.
    pub const fn cc(self, param: Param) -> Option<(u8, u8)> {
        match (self, param) {
            (Self::Track(n), Param::Level) => Some((n, 7)),
            (Self::Track(n), Param::Pan) => Some((n, 10)),
            (Self::Track(n), Param::Status) => Some((n, 3)),
            (Self::Input(n), Param::Level) => Some((n, 68)),
            (Self::Input(n), Param::Pan) => Some((n, 70)),
            _ => None,
        }
    }

    pub const fn from_cc(channel: u8, cc: u8) -> Option<(Self, Param)> {
        match (channel, cc) {
            (0..16, 7) => Some((Self::Track(channel), Param::Level)),
            (0..16, 10) => Some((Self::Track(channel), Param::Pan)),
            (0..16, 3) => Some((Self::Track(channel), Param::Status)),
            (0..10, 68) => Some((Self::Input(channel), Param::Level)),
            (0..10, 70) => Some((Self::Input(channel), Param::Pan)),
            _ => None,
        }
    }
}

impl fmt::Display for Strip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Track(n) => write!(f, "t{}", n + 1),
            Self::Input(n) => write!(f, "i{}", n + 1),
        }
    }
}

impl FromStr for Strip {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let error = || format!("\"{s}\" is not a strip; use t1 to t16 or i1 to i10");
        let number = |text: &str, limit| {
            text.parse::<u8>()
                .ok()
                .filter(|n| (1..=limit).contains(n))
                .map(|n| n - 1)
        };
        match s.split_at_checked(1) {
            Some(("t" | "T", n)) => number(n, 16).map(Self::Track),
            Some(("i" | "I", n)) => number(n, 10).map(Self::Input),
            _ => None,
        }
        .ok_or_else(error)
    }
}

impl TryFrom<String> for Strip {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Strip> for String {
    fn from(strip: Strip) -> Self {
        strip.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackStatus {
    Mute,
    Play,
    Arm,
    Source,
}

impl TrackStatus {
    /// `None` for a code the recorder's manual does not list.
    pub const fn from_register(value: u8) -> Option<Self> {
        match value {
            0x00 | 0x40 => Some(Self::Source),
            0x01 => Some(Self::Play),
            0x02 | 0x22 => Some(Self::Arm),
            0x41 => Some(Self::Mute),
            _ => None,
        }
    }

    /// Controller 3 carries the status in four bands of 32.
    pub const fn from_cc(value: u8) -> Self {
        match value {
            0..32 => Self::Mute,
            32..64 => Self::Play,
            64..96 => Self::Arm,
            _ => Self::Source,
        }
    }

    pub const fn to_cc(self) -> u8 {
        match self {
            Self::Mute => 0,
            Self::Play => 32,
            Self::Arm => 64,
            Self::Source => 96,
        }
    }

    pub const fn to_register(self) -> u8 {
        match self {
            Self::Mute => 0x41,
            Self::Play => 0x01,
            Self::Arm => 0x02,
            Self::Source => 0x00,
        }
    }
}

/// Fader positions whose level Roland documents.
pub const fn level_db(value: u8) -> Option<&'static str> {
    match value {
        0 => Some("-inf"),
        100 => Some("0 dB"),
        127 => Some("+6 dB"),
        _ => None,
    }
}

/// Level of meter codes 1 to 54, from the MIDI Implementation, p. 25.
const METER_DB: [f32; 54] = [
    -51.0, -48.0, -46.0, -44.0, -42.0, -40.0, -38.0, -36.0, -34.0, -32.0, -30.0, -28.0, -26.0,
    -25.0, -24.0, -23.0, -22.0, -21.0, -20.0, -19.0, -18.0, -17.0, -16.0, -15.0, -14.0, -13.0,
    -12.5, -12.0, -11.0, -10.0, -9.0, -8.5, -8.0, -7.5, -7.0, -6.5, -6.0, -5.5, -5.0, -4.5, -4.0,
    -3.5, -3.0, -2.5, -2.25, -2.0, -1.75, -1.5, -1.25, -1.0, -0.75, -0.5, -0.25, 0.0,
];

/// Code 0 is silence (negative infinity). Codes above 54 are not valid.
pub fn meter_db(code: u8) -> Option<f32> {
    match code {
        0 => Some(f32::NEG_INFINITY),
        _ => METER_DB.get(usize::from(code) - 1).copied(),
    }
}
