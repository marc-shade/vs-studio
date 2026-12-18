use crate::{Addr, BUSSES};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// 16 tracks followed by 10 inputs.
pub const STRIPS: usize = 26;

/// A mixer strip. Numbers start at 0 here and at 1 in text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Strip {
    Track(u8),
    Input(u8),
}

/// One of the four effect units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Fx1,
    Fx2,
    Fx3,
    Fx4,
}

impl Unit {
    pub const ALL: [Self; 4] = [Self::Fx1, Self::Fx2, Self::Fx3, Self::Fx4];
}

/// Where a strip can send to, besides the mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Bus {
    Fx(Unit),
    Aux,
}

impl Bus {
    pub const ALL: [Self; 5] =
        [Self::Fx(Unit::Fx1), Self::Fx(Unit::Fx2), Self::Fx(Unit::Fx3), Self::Fx(Unit::Fx4), Self::Aux];

    const fn number(self) -> u8 {
        match self {
            Self::Fx(unit) => unit as u8,
            Self::Aux => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SendPart {
    /// 0 off, 1 before the fader, 2 after it.
    Switch,
    Level,
    Pan,
}

/// An effect unit in the strip's own signal path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InsertPart {
    /// See [`INSERT_MODES`].
    Mode,
    /// See [`INSERT_DB`].
    Send,
    Return,
}

pub const SEND_SWITCH: [&str; 3] = ["Off", "Pre", "Post"];
pub const INSERT_MODES: [&str; 5] = ["Off", "Ins", "InsL", "InsR", "InsS"];
pub const INSERT_DB: [i8; 9] = [-42, -36, -30, -24, -18, -12, -6, 0, 6];

/// Whether the EQ of all strips has 2 bands (0) or 3 (1).
pub const EQ_MODE: Addr = Addr::new(2, 17, 0x36);

/// A setting every strip has. In text it is the name from [`Param::name`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Param {
    Level,
    Pan,
    /// Track status register. Inputs have none.
    Status,
    Mute,
    Solo,
    Phase,
    FaderGroup,
    EqOn,
    LowFreq,
    LowGain,
    MidFreq,
    MidGain,
    MidQ,
    HighFreq,
    HighGain,
    Send(Bus, SendPart),
    Insert(Unit, InsertPart),
    /// Active V-Track, 0 to 15. Inputs have none.
    Take,
    /// Whether the strip feeds a bus, 0 to 15.
    Route(u8),
    /// Channel Link: an odd strip and the next one are a stereo pair. Only read
    /// here; see [`Param::is_shared`].
    Link,
}

impl Param {
    pub const COUNT: usize = 15 + 3 * Bus::ALL.len() + 3 * Unit::ALL.len() + 1 + BUSSES + 1;
    pub const ALL: [Self; Self::COUNT] = Self::all();
    /// What the desk itself shows.
    pub const DESK: [Self; 7] =
        [Self::Level, Self::Pan, Self::Status, Self::Mute, Self::Solo, Self::Phase, Self::FaderGroup];

    const fn all() -> [Self; Self::COUNT] {
        let mut all = [Self::Level; Self::COUNT];
        let single = [
            Self::Level,
            Self::Pan,
            Self::Status,
            Self::Mute,
            Self::Solo,
            Self::Phase,
            Self::FaderGroup,
            Self::EqOn,
            Self::LowFreq,
            Self::LowGain,
            Self::MidFreq,
            Self::MidGain,
            Self::MidQ,
            Self::HighFreq,
            Self::HighGain,
        ];
        let mut n = 0;
        while n < single.len() {
            all[n] = single[n];
            n += 1;
        }
        let mut bus = 0;
        while bus < Bus::ALL.len() {
            all[n] = Self::Send(Bus::ALL[bus], SendPart::Switch);
            all[n + 1] = Self::Send(Bus::ALL[bus], SendPart::Level);
            all[n + 2] = Self::Send(Bus::ALL[bus], SendPart::Pan);
            (n, bus) = (n + 3, bus + 1);
        }
        let mut unit = 0;
        while unit < Unit::ALL.len() {
            all[n] = Self::Insert(Unit::ALL[unit], InsertPart::Mode);
            all[n + 1] = Self::Insert(Unit::ALL[unit], InsertPart::Send);
            all[n + 2] = Self::Insert(Unit::ALL[unit], InsertPart::Return);
            (n, unit) = (n + 3, unit + 1);
        }
        all[n] = Self::Take;
        let mut bus = 0;
        while bus < BUSSES {
            all[n + 1 + bus] = Self::Route(bus as u8);
            bus += 1;
        }
        all[n + 1 + BUSSES] = Self::Link;
        all
    }

    /// Position in [`ALL`](Self::ALL).
    pub const fn index(self) -> usize {
        match self {
            Self::Level => 0,
            Self::Pan => 1,
            Self::Status => 2,
            Self::Mute => 3,
            Self::Solo => 4,
            Self::Phase => 5,
            Self::FaderGroup => 6,
            Self::EqOn => 7,
            Self::LowFreq => 8,
            Self::LowGain => 9,
            Self::MidFreq => 10,
            Self::MidGain => 11,
            Self::MidQ => 12,
            Self::HighFreq => 13,
            Self::HighGain => 14,
            Self::Send(bus, part) => 15 + 3 * bus.number() as usize + part as usize,
            Self::Insert(unit, part) => 30 + 3 * unit as usize + part as usize,
            Self::Take => 42,
            Self::Route(bus) => 43 + bus as usize,
            Self::Link => 43 + BUSSES,
        }
    }

    /// EQ and sends. A linked pair has one of each, on its odd strip: there
    /// the recorder listens to controllers. It also keeps registers for the
    /// even strip, and lets them be written.
    pub const fn is_shared(self) -> bool {
        matches!(self.index(), 7..=29)
    }

    /// Exists only while the recorder's EQ has three bands.
    pub const fn is_mid_band(self) -> bool {
        matches!(self, Self::MidFreq | Self::MidGain | Self::MidQ)
    }

    pub const fn name(self) -> &'static str {
        NAMES[self.index()]
    }

    /// Register of track 1. The other tracks follow one by one.
    pub const fn base(self) -> Addr {
        match self {
            Self::Level => Addr::new(2, 6, 0x20),
            Self::Pan => Addr::new(2, 6, 0x60),
            Self::Status => Addr::new(2, 0, 0x00),
            Self::Mute => Addr::new(2, 15, 0x40),
            Self::Solo => Addr::new(2, 15, 0x20),
            Self::Phase => Addr::new(2, 0, 0x60),
            Self::FaderGroup => Addr::new(2, 17, 0x40),
            // The EQ, the inserts and the sends are three runs of groups, 32
            // registers apart.
            Self::EqOn
            | Self::LowFreq
            | Self::LowGain
            | Self::MidFreq
            | Self::MidGain
            | Self::MidQ
            | Self::HighFreq
            | Self::HighGain => Addr::new(2, 1, 0x20).offset(32 * (self.index() as u16 - 7)),
            Self::Insert(..) => Addr::new(2, 3, 0x20).offset(32 * (self.index() as u16 - 30)),
            Self::Send(..) => Addr::new(2, 11, 0x20).offset(32 * (self.index() as u16 - 15)),
            Self::Take => Addr::new(2, 0, 0x10),
            Self::Link => Addr::new(2, 15, 0x60),
            Self::Route(bus) => Addr::new(2, 7, 0x20).offset(16 * bus as u16),
        }
    }

    /// Register of input 1, if inputs have this setting.
    const fn input_base(self) -> Option<Addr> {
        match self {
            Self::Status | Self::Take => None,
            Self::Route(_) => Some(self.base().offset(16 * BUSSES as u16)),
            _ => Some(self.base().offset(16)),
        }
    }

    /// Legal values. Status is read here and changed through [`TrackStatus`].
    pub const fn range(self) -> std::ops::RangeInclusive<u8> {
        match self {
            Self::Pan | Self::Send(_, SendPart::Pan) => 1..=127,
            Self::Status => 0..=0x41,
            Self::Mute | Self::Solo | Self::Phase | Self::EqOn | Self::Route(_) | Self::Link => 0..=1,
            Self::Take => 0..=15,
            Self::FaderGroup => 0..=8,
            Self::Send(_, SendPart::Switch) => 0..=2,
            Self::Insert(_, InsertPart::Mode) => 0..=4,
            Self::Insert(..) => 0..=8,
            _ => 0..=127,
        }
    }

    /// A value as the recorder's display writes it, where the manual says how.
    pub fn text(self, value: u8) -> String {
        let listed = |names: &[&str]| names.get(usize::from(value)).map(|s| s.to_string());
        match self {
            Self::Pan | Self::Send(_, SendPart::Pan) => Some(pan_text(value)),
            Self::Take => Some(format!("V-Track {}", value + 1)),
            Self::Mute | Self::Solo | Self::Phase | Self::EqOn | Self::Route(_) | Self::Link => {
                listed(&["Off", "On"])
            }
            Self::FaderGroup if value == 0 => Some("Off".into()),
            Self::Send(_, SendPart::Switch) => listed(&SEND_SWITCH),
            Self::Insert(_, InsertPart::Mode) => listed(&INSERT_MODES),
            Self::Insert(..) => INSERT_DB.get(usize::from(value)).map(|db| decibels(*db)),
            _ => None,
        }
        .unwrap_or_else(|| value.to_string())
    }

    /// Reads a value as [`text`](Self::text) writes it, or as a plain number.
    /// Insert levels are always in dB, and V-Tracks count from 1: a plain
    /// number could mean two things there.
    pub fn parse_value(self, text: &str) -> Result<u8, String> {
        let plain =
            |s: &str| s.to_ascii_lowercase().replace([' ', '+'], "").trim_end_matches("db").to_owned();
        let plain = |s: &str| plain(s).trim_start_matches("v-track").to_owned();
        let written = matches!(self, Self::Insert(_, InsertPart::Send | InsertPart::Return) | Self::Take);
        let number = text.parse().ok().filter(|_| !written);
        number.or_else(|| self.range().find(|v| plain(&self.text(*v)) == plain(text))).ok_or_else(|| {
            let (first, last) = (self.text(*self.range().start()), self.text(*self.range().end()));
            format!("\"{text}\" is not a value for {self}; it goes from {first} to {last}")
        })
    }

    /// The controller on a track's channel, for what the recorder takes as CC.
    const fn track_cc(self) -> Option<u8> {
        match self {
            Self::Level => Some(7),
            Self::Pan => Some(10),
            Self::Status => Some(3),
            Self::LowFreq => Some(12),
            Self::LowGain => Some(13),
            Self::MidFreq => Some(14),
            Self::MidGain => Some(15),
            Self::MidQ => Some(16),
            Self::HighFreq => Some(17),
            Self::HighGain => Some(18),
            Self::Send(bus, SendPart::Level) => Some(19 + 2 * bus.number()),
            Self::Send(bus, SendPart::Pan) => Some(20 + 2 * bus.number()),
            _ => None,
        }
    }
}

const NAMES: [&str; Param::COUNT] = [
    "level",
    "pan",
    "status",
    "mute",
    "solo",
    "phase",
    "fader_group",
    "eq_on",
    "low_freq",
    "low_gain",
    "mid_freq",
    "mid_gain",
    "mid_q",
    "high_freq",
    "high_gain",
    "fx1_switch",
    "fx1_level",
    "fx1_pan",
    "fx2_switch",
    "fx2_level",
    "fx2_pan",
    "fx3_switch",
    "fx3_level",
    "fx3_pan",
    "fx4_switch",
    "fx4_level",
    "fx4_pan",
    "aux_switch",
    "aux_level",
    "aux_pan",
    "insert1_mode",
    "insert1_send",
    "insert1_return",
    "insert2_mode",
    "insert2_send",
    "insert2_return",
    "insert3_mode",
    "insert3_send",
    "insert3_return",
    "insert4_mode",
    "insert4_send",
    "insert4_return",
    "take",
    "bus1",
    "bus2",
    "bus3",
    "bus4",
    "bus5",
    "bus6",
    "bus7",
    "bus8",
    "bus9",
    "bus10",
    "bus11",
    "bus12",
    "bus13",
    "bus14",
    "bus15",
    "bus16",
    "link",
];

impl fmt::Display for Param {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for Param {
    type Err = String;
    /// Takes `low-gain` as well as `low_gain`.
    fn from_str(s: &str) -> Result<Self, String> {
        let name = s.to_ascii_lowercase().replace('-', "_");
        Self::ALL
            .into_iter()
            .find(|p| p.name() == name)
            .ok_or_else(|| format!("\"{s}\" is not a setting; use one of {}", NAMES.join(", ")))
    }
}

impl TryFrom<String> for Param {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Param> for String {
    fn from(param: Param) -> Self {
        param.name().into()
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
    pub const fn address(self, param: Param) -> Option<Addr> {
        match (self, param.input_base()) {
            (Self::Track(n), _) => Some(param.base().offset(n as u16)),
            (Self::Input(n), Some(base)) => Some(base.offset(n as u16)),
            (Self::Input(_), None) => None,
        }
    }

    /// Which strip parameter a register holds.
    pub fn locate(addr: Addr) -> Option<(Self, Param)> {
        Param::ALL.into_iter().find_map(|param| {
            let nth = |base, count| addr.distance(base).filter(|n| *n < count).map(|n| n as u8);
            let track = nth(param.base(), 16).map(Self::Track);
            let input = || nth(param.input_base()?, 10).map(Self::Input);
            Some((track.or_else(input)?, param))
        })
    }

    /// MIDI channel and controller, for the parameters the recorder takes as CC.
    pub const fn cc(self, param: Param) -> Option<(u8, u8)> {
        match (self, param) {
            (Self::Input(_), Param::Status) => None,
            (Self::Input(n), Param::Level) => Some((n, 68)),
            (Self::Input(n), Param::Pan) => Some((n, 70)),
            (Self::Track(n), _) => match param.track_cc() {
                Some(cc) => Some((n, cc)),
                None => None,
            },
            (Self::Input(n), _) => match param.track_cc() {
                Some(cc) => Some((n, cc + 59)),
                None => None,
            },
        }
    }

    pub fn from_cc(channel: u8, cc: u8) -> Option<(Self, Param)> {
        let track = (channel < 16).then_some(Self::Track(channel));
        let input = (channel < 10).then_some(Self::Input(channel));
        [track, input].into_iter().flatten().find_map(|strip| {
            let param = Param::ALL.into_iter().find(|p| strip.cc(*p) == Some((channel, cc)))?;
            Some((strip, param))
        })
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
        let number =
            |text: &str, limit| text.parse::<u8>().ok().filter(|n| (1..=limit).contains(n)).map(|n| n - 1);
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

/// How the recorder's display writes a pan value.
pub fn pan_text(value: u8) -> String {
    match value {
        0..64 => format!("L{}", 64 - value),
        64 => "0".into(),
        _ => format!("R{}", value - 64),
    }
}

pub(crate) fn decibels(db: i8) -> String {
    if db > 0 { format!("+{db} dB") } else { format!("{db} dB") }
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
    -51.0, -48.0, -46.0, -44.0, -42.0, -40.0, -38.0, -36.0, -34.0, -32.0, -30.0, -28.0, -26.0, -25.0, -24.0,
    -23.0, -22.0, -21.0, -20.0, -19.0, -18.0, -17.0, -16.0, -15.0, -14.0, -13.0, -12.5, -12.0, -11.0, -10.0,
    -9.0, -8.5, -8.0, -7.5, -7.0, -6.5, -6.0, -5.5, -5.0, -4.5, -4.0, -3.5, -3.0, -2.5, -2.25, -2.0, -1.75,
    -1.5, -1.25, -1.0, -0.75, -0.5, -0.25, 0.0,
];

/// Code 0 is silence (negative infinity). Codes above 54 are not valid.
pub fn meter_db(code: u8) -> Option<f32> {
    match code {
        0 => Some(f32::NEG_INFINITY),
        _ => METER_DB.get(usize::from(code) - 1).copied(),
    }
}
