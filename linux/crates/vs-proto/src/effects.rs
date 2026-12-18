//! The four effect units: their algorithms, and settings every unit has.
//!
//! The algorithms come from the same list as on the Atari, `vsfx.json`.

use crate::{Addr, INSERT_DB, Unit};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr, sync::OnceLock};

/// Length of one unit's registers as far as any algorithm uses them: the
/// number and name of the algorithm, then its fields.
pub const UNIT_LEN: u16 = 108;
/// The fields start here.
pub const HEADER_LEN: u8 = 14;
/// Patches are numbered as bank times 100 plus program. Banks 0 to 2 hold the
/// recorder's own, 3 and 4 the user's.
pub const PATCHES: u16 = 500;

impl Unit {
    pub const fn addr(self) -> Addr {
        Addr::new(4, self as u8, 0)
    }

    /// The unit whose registers start with this address, and how far it is in.
    pub fn locate(addr: Addr) -> Option<(Self, u8)> {
        let [block, bank, offset] = addr.bytes();
        Some((*Self::ALL.get(usize::from(bank)).filter(|_| block == 4)?, offset))
    }

    /// Five algorithms run only on the first unit of a pair.
    pub fn can_run(self, algorithm: u8) -> bool {
        let first = matches!(self, Self::Fx1 | Self::Fx3);
        usize::from(algorithm) < Algorithm::all().len()
            && (first || !matches!(algorithm, 0 | 17 | 27 | 28 | 35))
    }

    /// The unit that shares its processor with this one.
    pub const fn partner(self) -> Self {
        match self {
            Self::Fx1 => Self::Fx2,
            Self::Fx2 => Self::Fx1,
            Self::Fx3 => Self::Fx4,
            Self::Fx4 => Self::Fx3,
        }
    }

    /// Bank select and program change for a patch.
    pub fn patch(self, number: u16) -> Option<[Vec<u8>; 3]> {
        if number >= PATCHES || (210..300).contains(&number) {
            return None;
        }
        let (bank, program) = ((number / 100) as u8, (number % 100) as u8);
        let channel = self as u8;
        Some([vec![0xB0 | channel, 0, 0], vec![0xB0 | channel, 32, bank], vec![0xC0 | channel, program]])
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fx{}", *self as u8 + 1)
    }
}

impl FromStr for Unit {
    type Err = String;
    /// `fx1` or `1`.
    fn from_str(text: &str) -> Result<Self, String> {
        let number = text.to_lowercase();
        Self::ALL
            .into_iter()
            .find(|unit| unit.to_string() == number || unit.to_string()[2..] == number)
            .ok_or_else(|| format!("\"{text}\" is not an effect unit. They are fx1 to fx4."))
    }
}

/// A setting every effect unit has, whatever its algorithm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitParam {
    /// Level at which it comes back into the mix.
    Return,
    /// Whether it is inserted into the master.
    Insert,
    /// See [`INSERT_DB`].
    InsertSend,
    InsertReturn,
}

impl UnitParam {
    pub const ALL: [Self; 4] = [Self::Return, Self::Insert, Self::InsertSend, Self::InsertReturn];

    pub const fn address(self, unit: Unit) -> Addr {
        let unit = unit as u16;
        match self {
            Self::Return => Addr::new(2, 16, 0x3F).offset(0x16 * unit),
            _ => Addr::new(2, 17, 0x16).offset(3 * unit + self as u16 - 1),
        }
    }

    pub fn locate(addr: Addr) -> Option<(Unit, Self)> {
        let all = Unit::ALL.into_iter().flat_map(|unit| Self::ALL.map(|param| (unit, param)));
        all.into_iter().find(|(unit, param)| param.address(*unit) == addr)
    }

    /// Channel and controller, when the recorder has one for it.
    pub const fn cc(self, unit: Unit) -> Option<(u8, u8)> {
        match self {
            Self::Return => Some((11 + unit as u8, 68)),
            _ => None,
        }
    }

    pub const fn high(self) -> u8 {
        match self {
            Self::Return => 127,
            Self::Insert => 1,
            _ => INSERT_DB.len() as u8 - 1,
        }
    }

    pub fn text(self, value: u8) -> String {
        match (self, INSERT_DB.get(usize::from(value))) {
            (Self::Insert, _) => if value == 0 { "Off" } else { "On" }.into(),
            (Self::InsertSend | Self::InsertReturn, Some(db)) => crate::mixer::decibels(*db),
            _ => value.to_string(),
        }
    }
}

/// One of the recorder's 36 effects.
#[derive(Debug, Deserialize)]
pub struct Algorithm {
    #[serde(rename = "algorithm")]
    pub number: u8,
    pub name: String,
    pub fields: Vec<Field>,
}

/// A setting of one algorithm.
#[derive(Debug, Deserialize)]
#[serde(from = "(u8, u8, i16, i16, String)")]
pub struct Field {
    /// Where its one or two bytes are among the unit's registers.
    pub address: u8,
    pub width: u8,
    pub low: i16,
    pub high: i16,
    /// The manual's name, such as `Reverb: Pre Delay`.
    pub name: String,
}

impl From<(u8, u8, i16, i16, String)> for Field {
    fn from((address, width, low, high, name): (u8, u8, i16, i16, String)) -> Self {
        Self { address, width, low, high, name }
    }
}

impl Algorithm {
    pub fn all() -> &'static [Self] {
        static ALL: OnceLock<Vec<Algorithm>> = OnceLock::new();
        ALL.get_or_init(|| {
            let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../vsfx.json"));
            serde_json::from_str(text).expect("the list is part of the program and tested")
        })
    }

    pub fn get(number: u16) -> Option<&'static Self> {
        Self::all().get(usize::from(number))
    }
}

impl Field {
    /// The recorder takes registers in pairs. This is where the pair starts.
    pub const fn pair(&self) -> u8 {
        self.address & !1
    }

    /// `Reverb` and `Pre Delay`, or `None` and the name.
    pub fn split_name(&self) -> (Option<&str>, &str) {
        match self.name.split_once(": ") {
            Some((part, name)) => (Some(part), name),
            None => (None, &self.name),
        }
    }

    pub fn is_switch(&self) -> bool {
        (self.low, self.high) == (0, 1) && (self.name.ends_with("SW") || self.name.ends_with("Switch"))
    }

    pub fn contains(&self, value: i16) -> bool {
        (self.low..=self.high).contains(&value)
    }

    /// Its value in a pair of registers.
    pub fn decode(&self, pair: [u8; 2]) -> i16 {
        let (value, sign) = match self.width {
            1 => (i16::from(pair[usize::from(self.address & 1)]), 64),
            _ => (i16::from(pair[0]) << 7 | i16::from(pair[1]), 8192),
        };
        if self.low < 0 && value & sign != 0 { value - 2 * sign } else { value }
    }

    /// Puts a value into its pair. The other byte stays, if it is another's.
    pub fn encode(&self, value: i16, mut pair: [u8; 2]) -> [u8; 2] {
        let low = value as u8 & 127;
        if self.width == 1 {
            pair[usize::from(self.address & 1)] = low;
            return pair;
        }
        [(value >> 7) as u8 & 127, low]
    }
}
