//! V-Tracks and the recorder's remote commands for the audio on them.
//! Times are blocks of 16 samples.

use crate::time_text;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// The last block the recorder can address.
pub const MAX_BLOCK: u32 = (1 << 28) - 1;
pub const NAME_LEN: usize = 16;
/// A waveform has no more points than this in one answer of the port.
pub const MAX_POINTS: u16 = 256;
/// A point of a waveform stands for fewer blocks than this.
pub const MAX_STEP: u16 = 1 << 14;
/// Loudest point of a waveform. Each step is 1 dB, and 0 is silence.
pub const FULL_SCALE: u8 = 127;

/// One of the 16 takes of one of the 16 tracks. In text it is `t3v2`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct VTrack {
    number: u8,
}

impl VTrack {
    /// Both count from 0. None above 15.
    pub const fn new(track: u8, take: u8) -> Option<Self> {
        if track < 16 && take < 16 { Some(Self { number: track * 16 + take }) } else { None }
    }

    pub const fn track(self) -> u8 {
        self.number / 16
    }

    pub const fn take(self) -> u8 {
        self.number % 16
    }

    const fn bytes(self) -> [u8; 2] {
        [self.number >> 7, self.number & 127]
    }

    fn from_bytes([high, low]: [u8; 2]) -> Option<Self> {
        (high < 2).then_some(Self { number: high << 7 | low })
    }
}

impl fmt::Display for VTrack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&format!("t{}v{}", self.track() + 1, self.take() + 1))
    }
}

impl FromStr for VTrack {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let lower = s.to_ascii_lowercase();
        let parts = lower.strip_prefix('t').and_then(|rest| rest.split_once('v'));
        let number = |s: &str| s.parse::<u8>().ok()?.checked_sub(1);
        parts
            .and_then(|(track, take)| Self::new(number(track)?, number(take)?))
            .ok_or_else(|| format!("{s:?} is not a V-Track. Use t1v1 to t16v16."))
    }
}

impl TryFrom<String> for VTrack {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<VTrack> for String {
    fn from(v: VTrack) -> Self {
        v.to_string()
    }
}

/// From a block up to another one, which is not included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const fn blocks(self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    const fn is_valid(self) -> bool {
        self.start < self.end && self.end <= MAX_BLOCK
    }
}

/// Changes to the recorder's audio. All of them can be undone there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum Edit {
    /// Put a copy of the span at `at`, over what is there.
    Copy {
        from: VTrack,
        span: Span,
        to: VTrack,
        at: u32,
    },
    Move {
        from: VTrack,
        span: Span,
        to: VTrack,
        at: u32,
    },
    /// Open an empty gap. What follows moves later.
    Insert {
        take: VTrack,
        span: Span,
    },
    /// Remove the span. What follows moves earlier.
    Cut {
        take: VTrack,
        span: Span,
    },
    /// Silence the span.
    Erase {
        take: VTrack,
        span: Span,
    },
    Swap {
        a: VTrack,
        b: VTrack,
    },
    Undo,
    Redo,
    /// Up to 16 printable characters.
    Rename {
        take: VTrack,
        name: String,
    },
}

impl Edit {
    /// What to send to the recorder's remote address, or None when a value is
    /// out of range.
    pub fn message(&self) -> Option<Vec<u8>> {
        let spans = |command: u8, span: Span, take: VTrack| {
            let mut out = vec![command];
            out.extend(digits(span.start));
            out.extend(digits(span.end));
            out.extend([0, 1]);
            out.extend(take.bytes());
            span.is_valid().then_some(out)
        };
        let copies = |command: u8, from: VTrack, span: Span, to: VTrack, at: u32| {
            let mut out = vec![command];
            // The third time is the place in the source that lands on `at`.
            for time in [span.start, span.end, span.start, at] {
                out.extend(digits(time));
            }
            if command == 0x14 {
                out.push(1); // Once.
            }
            out.extend([0, 0, 1]); // Not inserted, one V-Track.
            out.extend(from.bytes());
            out.extend(to.bytes());
            let fits = at.checked_add(span.blocks()).is_some_and(|end| end <= MAX_BLOCK);
            (span.is_valid() && fits).then_some(out)
        };
        match *self {
            Self::Copy { from, span, to, at } => copies(0x14, from, span, to, at),
            Self::Move { from, span, to, at } => copies(0x15, from, span, to, at),
            Self::Swap { a, b } => {
                let ([a0, a1], [b0, b1]) = (a.bytes(), b.bytes());
                (a != b).then(|| vec![0x16, 0, 1, a0, a1, b0, b1])
            }
            Self::Insert { take, span } => spans(0x17, span, take),
            Self::Cut { take, span } => spans(0x18, span, take),
            Self::Erase { take, span } => spans(0x19, span, take),
            Self::Undo => Some(vec![2, 0, 0, 1]),
            Self::Redo => Some(vec![3]),
            Self::Rename { take, ref name } => {
                let mut out = vec![0x0D];
                out.extend(take.bytes());
                out.extend(name.bytes());
                out.resize(3 + NAME_LEN, b' ');
                (name.len() <= NAME_LEN && name.bytes().all(|c| (0x20..0x7F).contains(&c))).then_some(out)
            }
        }
    }

    /// What an edit will do: the question, and the explanation.
    pub fn words(&self, rate: u32) -> (String, String) {
        let time = |block| time_text(block, rate);
        let part = |span: Span| format!("{} to {}", time(span.start), time(span.end));
        let copied = |verb: &str, from: VTrack, span: Span, to: VTrack, at: u32| {
            (
                format!("{verb} {} of {from} to {to}?", part(span)),
                format!(
                    "It replaces what {to} has from {} to {}.",
                    time(at),
                    time(at.saturating_add(span.blocks()))
                ),
            )
        };
        let undo = "The recorder can undo this.";
        let (title, text) = match *self {
            Self::Copy { from, span, to, at } => copied("Copy", from, span, to, at),
            Self::Move { from, span, to, at } => {
                let (title, text) = copied("Move", from, span, to, at);
                (title, format!("{text} The part it came from is silent afterwards."))
            }
            Self::Insert { take, span } => (
                format!("Insert silence into {take}, {}?", part(span)),
                format!("What follows moves later by {}.", time(span.blocks())),
            ),
            Self::Cut { take, span } => (
                format!("Cut {} out of {take}?", part(span)),
                format!("What follows moves earlier by {}.", time(span.blocks())),
            ),
            Self::Erase { take, span } => (
                format!("Erase {} of {take}?", part(span)),
                "The part is silent afterwards. Nothing moves.".into(),
            ),
            Self::Swap { a, b } => {
                (format!("Swap {a} and {b}?"), "All audio on the two V-Tracks changes places.".into())
            }
            Self::Undo => {
                let text =
                    "It takes back its last change, even when that was a recording. Redo brings it again.";
                return ("Undo the recorder's last change?".into(), text.into());
            }
            Self::Redo => {
                return (
                    "Redo what was undone?".into(),
                    "The recorder makes the change again that Undo took back.".into(),
                );
            }
            Self::Rename { take, ref name } => {
                (format!("Call {take} \"{name}\"?"), "Only the name changes.".into())
            }
        };
        (title, format!("{text} {undo}"))
    }

    /// Whether it changes where audio is, and not only a name.
    pub const fn moves_audio(&self) -> bool {
        !matches!(self, Self::Rename { .. })
    }
}

/// Questions about the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "read", rename_all = "snake_case")]
pub enum AudioRead {
    Name {
        take: VTrack,
    },
    /// How many pieces of recorded audio are on it.
    Events {
        take: VTrack,
    },
    /// The peak of every `step` blocks, `points` times.
    Wave {
        take: VTrack,
        start: u32,
        step: u16,
        points: u16,
    },
}

impl AudioRead {
    pub fn message(self) -> Option<Vec<u8>> {
        let short = |command: u8, take: VTrack| vec![command, take.bytes()[0], take.bytes()[1]];
        Some(match self {
            Self::Name { take } => short(0x0C, take),
            Self::Events { take } => short(0x10, take),
            Self::Wave { take, start, step, points } => {
                let length = u32::from(step) * u32::from(points);
                let fits = start.checked_add(length).is_some_and(|end| end <= MAX_BLOCK);
                if !(1..MAX_STEP).contains(&step) || !(1..=MAX_POINTS).contains(&points) || !fits {
                    return None;
                }
                let mut out = short(0x0A, take);
                out.extend(digits(start));
                out.extend(digits(length));
                out.extend([(step >> 7) as u8, step as u8 & 127]);
                out.extend([0, PACKET as u8]);
                out
            }
        })
    }
}

/// Length of a waveform message, of which the first five bytes are not points.
const PACKET: usize = 37;

/// What the recorder answers to a remote command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteReply {
    /// An edit was made, or an answer is complete.
    Complete,
    /// 1: busy, 5: protected, and others.
    Error(u8),
    /// Where the transport is.
    Now(u32),
    Wave {
        take: VTrack,
        packet: u16,
        points: Vec<u8>,
    },
    Name {
        take: VTrack,
        name: String,
    },
    Events {
        take: VTrack,
        count: u32,
    },
}

impl RemoteReply {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let take = |a, b| VTrack::from_bytes([a, b]);
        Some(match *data {
            [0x40] | [0x41, 0] => Self::Complete,
            [0x41, code] => Self::Error(code),
            [0x42, a, b, c, d, ..] => Self::Now(number(&[a, b, c, d])),
            [0x43, a, b, n0, n1, ref points @ ..] if !points.is_empty() => {
                Self::Wave { take: take(a, b)?, packet: number(&[n0, n1]) as u16, points: points.into() }
            }
            [0x45, a, b, ref name @ ..]
                if name.len() == NAME_LEN && name.iter().all(|c| (0x20..0x7F).contains(c)) =>
            {
                let name = String::from_utf8_lossy(name).trim_end().to_owned();
                Self::Name { take: take(a, b)?, name }
            }
            // The first and the last event, then how many there are.
            [0x48, a, b, _, _, _, _, _, _, n0, n1, n2] => {
                Self::Events { take: take(a, b)?, count: number(&[n0, n1, n2]) }
            }
            _ => return None,
        })
    }
}

fn digits(value: u32) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (value >> shift) as u8 & 127)
}

fn number(digits: &[u8]) -> u32 {
    digits.iter().fold(0, |sum, d| sum << 7 | u32::from(d & 127))
}
