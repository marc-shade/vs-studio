use crate::{Addr, Timecode};
use serde::{Deserialize, Serialize};

/// Model ID of the VS-1680 in Roland data-transfer messages.
pub const MODEL: [u8; 2] = [0x00, 0x0E];
const ROLAND: u8 = 0x41;
const RQ1: u8 = 0x11;
const DT1: u8 = 0x12;
/// Remote operations (audio edits, names, position) share one address.
const REMOTE: Addr = Addr::new(5, 0, 0);
/// Longest SysEx body kept. The recorder's largest replies are far shorter.
const SYSEX_LIMIT: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incoming {
    /// A channel message. `b` is 0 for the two-byte kinds.
    Channel {
        status: u8,
        a: u8,
        b: u8,
    },
    SongPosition(u16),
    QuarterFrame(u8),
    Clock,
    Start,
    Continue,
    Stop,
    /// A complete frame, including the F0 and F7.
    SysEx(Vec<u8>),
}

/// Reassembles MIDI messages from a byte stream.
#[derive(Clone, Debug, Default)]
pub struct Parser {
    status: u8,
    first: Option<u8>,
    sysex: Option<Vec<u8>>,
}

impl Parser {
    pub fn feed(&mut self, byte: u8) -> Option<Incoming> {
        match byte {
            // Real-time bytes may fall inside any other message.
            0xF8 => Some(Incoming::Clock),
            0xFA => Some(Incoming::Start),
            0xFB => Some(Incoming::Continue),
            0xFC => Some(Incoming::Stop),
            0xF9 | 0xFD.. => None,
            0xF0 => {
                self.reset();
                self.sysex = Some(vec![0xF0]);
                None
            }
            0xF7 => {
                let frame = self.sysex.take();
                self.reset();
                frame.map(|mut f| {
                    f.push(0xF7);
                    Incoming::SysEx(f)
                })
            }
            0x80.. => {
                self.reset();
                if byte < 0xF4 {
                    self.status = byte;
                }
                None
            }
            data => self.data(data),
        }
    }

    fn reset(&mut self) {
        self.sysex = None;
        self.status = 0;
        self.first = None;
    }

    fn data(&mut self, byte: u8) -> Option<Incoming> {
        if let Some(frame) = &mut self.sysex {
            if frame.len() >= SYSEX_LIMIT {
                self.sysex = None;
            } else {
                frame.push(byte);
            }
            return None;
        }
        let status = self.status;
        if status == 0 {
            return None;
        }
        if status == 0xF1 {
            self.status = 0;
            return Some(Incoming::QuarterFrame(byte));
        }
        if status == 0xF3 {
            self.status = 0;
            return None;
        }
        if (0xC0..0xE0).contains(&status) {
            return Some(Incoming::Channel { status, a: byte, b: 0 });
        }
        let Some(a) = self.first.take() else {
            self.first = Some(byte);
            return None;
        };
        if status == 0xF2 {
            self.status = 0;
            return Some(Incoming::SongPosition(u16::from(a) | u16::from(byte) << 7));
        }
        Some(Incoming::Channel { status, a, b: byte })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub device: u8,
    pub maker: u8,
    pub family: [u8; 2],
    pub version: [u8; 4],
}

impl Identity {
    pub fn is_vs1680(&self) -> bool {
        self.maker == ROLAND && self.family == [0x0E, 0x01]
    }
}

/// A SysEx frame this recorder sent us.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// A transport button on the recorder itself.
    Pressed(Mmc),
    Data {
        addr: Addr,
        data: Vec<u8>,
    },
    Remote(Vec<u8>),
    Identity(Identity),
    Timecode(Timecode),
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)).wrapping_neg() & 127
}

/// Accepts only complete frames from a VS-1680 with the given wire device ID.
/// Identity replies are accepted from any device, because they tell us the ID.
pub fn decode(device: u8, frame: &[u8]) -> Option<Reply> {
    let body = frame.strip_prefix(&[0xF0])?.strip_suffix(&[0xF7])?;
    match *body {
        [0x7F, id, 0x01, 0x01, hr, mn, sc, fr] if id == device || id == 0x7F => {
            Timecode::new((hr >> 5) & 3, hr & 31, mn, sc, fr).map(Reply::Timecode)
        }
        // Sent when a transport button on the recorder is pressed, always as 7F.
        [0x7F, 0x7F, 0x06, button] => Some(Reply::Pressed(match button {
            1 => Mmc::Stop,
            2 | 3 => Mmc::Play,
            4 => Mmc::Forward,
            5 => Mmc::Rewind,
            6 => Mmc::Record,
            7 => Mmc::PunchOut,
            _ => return None,
        })),
        [0x7E, id, 0x06, 0x02, maker, f0, f1, 0, 0, v0, v1, v2, v3] if maker != 0 && id < 0x7F => {
            Some(Reply::Identity(Identity { device: id, maker, family: [f0, f1], version: [v0, v1, v2, v3] }))
        }
        [ROLAND, id, m0, m1, DT1, ref rest @ ..] if id == device && [m0, m1] == MODEL => {
            let (sum, payload) = rest.split_last()?;
            let (&[a, b, c], data) = payload.split_first_chunk::<3>()?;
            if data.is_empty() || checksum(payload) != *sum {
                return None;
            }
            let addr = Addr::new(a, b, c);
            Some(if addr == REMOTE {
                Reply::Remote(data.to_vec())
            } else {
                Reply::Data { addr, data: data.to_vec() }
            })
        }
        _ => None,
    }
}

fn roland(device: u8, command: u8, addr: Addr, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xF0, ROLAND, device, MODEL[0], MODEL[1], command];
    out.extend(addr.bytes());
    out.extend(data);
    out.push(checksum(&out[6..]));
    out.push(0xF7);
    out
}

/// Asks for `count` bytes starting at `addr`.
pub fn rq1(device: u8, addr: Addr, count: u16) -> Vec<u8> {
    let size = [(count >> 14) as u8, (count >> 7) as u8 & 127, count as u8 & 127];
    roland(device, RQ1, addr, &size)
}

/// Writes bytes starting at `addr`.
pub fn dt1(device: u8, addr: Addr, data: &[u8]) -> Vec<u8> {
    roland(device, DT1, addr, data)
}

pub fn remote(device: u8, data: &[u8]) -> Vec<u8> {
    dt1(device, REMOTE, data)
}

/// `None` asks every device to identify itself.
pub fn identity_request(device: Option<u8>) -> Vec<u8> {
    vec![0xF0, 0x7E, device.unwrap_or(0x7F), 0x06, 0x01, 0xF7]
}

/// MIDI Machine Control. Locator slots run from 0 to 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mmc {
    Stop,
    Play,
    Forward,
    Rewind,
    Record,
    PunchOut,
    LocateZero,
    Recall(u8),
    Store(u8),
}

pub fn mmc(device: u8, command: Mmc) -> Vec<u8> {
    let tail: &[u8] = match command {
        Mmc::Stop => &[1],
        Mmc::Play => &[3],
        Mmc::Forward => &[4],
        Mmc::Rewind => &[5],
        Mmc::Record => &[6],
        Mmc::PunchOut => &[7],
        Mmc::LocateZero => &[0x44, 6, 1, 0, 0, 0, 0, 0],
        Mmc::Recall(slot) => &[0x44, 2, 0, 8 + (slot & 7)],
        // MOVE: copy the selected time code (01) into the locator.
        Mmc::Store(slot) => &[0x4C, 2, 8 + (slot & 7), 1],
    };
    let mut out = vec![0xF0, 0x7F, device, 0x06];
    out.extend(tail);
    out.push(0xF7);
    out
}
