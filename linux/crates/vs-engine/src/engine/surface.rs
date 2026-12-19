//! A mixer with faders of its own, an Akai MIDImix, that moves the
//! recorder's tracks.
//!
//! Its faders have no motors. So that no level jumps, a control does nothing
//! until it passes the value that the recorder has, and moves it from then on.

use super::Engine;
use crate::{Command, State};
use serde::{Deserialize, Serialize};
use std::{array, time::Duration};
use vs_proto::{Bus, Incoming, Param, Parser, SendPart, Strip, TrackStatus, Unit};

/// What the three knobs and the fader of a column move, from the top down.
pub const COLUMN: [Param; 4] = [
    Param::Send(Bus::Fx(Unit::Fx1), SendPart::Level),
    Param::Send(Bus::Fx(Unit::Fx2), SendPart::Level),
    Param::Pan,
    Param::Level,
];
const COLUMNS: usize = 8;
const BANKS: [u8; 2] = [25, 26];
const LAMPS: usize = 2 * COLUMNS + BANKS.len();
/// How long a control that was just moved keeps its hold whatever the
/// recorder says: that can be the echo of a value from some moments before.
const GRIP: Duration = Duration::from_millis(500);

/// The mixer as it stands, as far as it has said so.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Surface {
    /// Its port is open.
    pub open: bool,
    /// 0 for tracks 1 to 8, 1 for tracks 9 to 16.
    pub bank: u8,
    /// Where each column's controls are, as in [`COLUMN`]. None until moved.
    pub at: [[Option<u8>; COLUMN.len()]; COLUMNS],
}

impl Surface {
    /// The first track it works, from 0.
    pub const fn first(&self) -> u8 {
        self.bank * COLUMNS as u8
    }

    /// Its controls work this strip now.
    pub fn works(&self, strip: Strip) -> bool {
        let first = self.first();
        self.open && matches!(strip, Strip::Track(n) if (first..first + COLUMNS as u8).contains(&n))
    }
}

#[derive(Default)]
pub(super) struct Hands {
    parser: Parser,
    /// When each control last moved the recorder's.
    moved: [[Option<Duration>; COLUMN.len()]; COLUMNS],
    /// The lamps as they were sent.
    lit: Option<[bool; LAMPS]>,
}

impl Hands {
    pub fn let_go(&mut self) {
        self.moved = Default::default();
    }
}

/// Column and place in it of a controller.
fn control(number: u8) -> Option<(usize, usize)> {
    let at = match number {
        16..=31 => number - 16,
        46..=61 => number - 46 + 16,
        _ => return None,
    };
    Some((usize::from(at) / COLUMN.len(), usize::from(at) % COLUMN.len()))
}

/// The button a lamp is in: mute and arm of a column, then the banks.
fn note(lamp: usize) -> u8 {
    match lamp.checked_sub(2 * COLUMNS) {
        Some(bank) => BANKS[bank],
        None => (1 + 3 * (lamp / 2) + 2 * (lamp % 2)) as u8,
    }
}

/// Puts out every lamp.
pub fn dark() -> [[u8; 3]; LAMPS] {
    array::from_fn(|lamp| [0x90, note(lamp), 0])
}

/// Whether a control that goes from `before` to `now` sets a value that the
/// recorder has at `there`: only if it passes that on its way, or if it was
/// this control that set it, `since` ago. `proofs/` proves that no level jumps
/// by it, and `tests/model.rs` that the proof is about this function.
pub fn takes_over(since: Option<Duration>, before: u8, now: u8, there: u8) -> bool {
    since.is_some_and(|since| since < GRIP) || (before.min(now)..=before.max(now)).contains(&there)
}

/// A control goes from 0, but not every setting does.
fn within(param: Param, value: u8) -> u8 {
    value.clamp(*param.range().start(), *param.range().end())
}

impl State {
    /// Where the mixer's control for this setting stands while the recorder
    /// has another value. It moves nothing until it passes that.
    pub fn waiting(&self, strip: Strip, param: Param) -> Option<u8> {
        let Strip::Track(track) = strip else { return None };
        if !self.surface.works(strip) {
            return None;
        }
        let row = COLUMN.iter().position(|p| *p == param)?;
        let column = usize::from(track - self.surface.first());
        let at = within(param, self.surface.at[column][row]?);
        let own = !param.is_shared() || self.leader(strip) == Some(strip);
        let now = self.strip(strip)[param].get()?;
        (own && at != now).then_some(at)
    }
}

impl Engine {
    /// The mixer's port was opened, or closed. Where its controls stand now
    /// is not known.
    pub fn surface_open(&mut self, open: bool) {
        self.hands = Hands::default();
        let surface = &mut self.state.surface;
        (surface.open, surface.at) = (open, Default::default());
    }

    /// Bytes from the mixer.
    pub fn surface_moved(&mut self, bytes: &[u8], now: Duration) {
        for byte in bytes {
            match self.hands.parser.feed(*byte) {
                Some(Incoming::Channel { status: 0xB0, a, b }) => {
                    if let Some((column, row)) = control(a) {
                        self.turn(column, row, b, now);
                    }
                }
                // A release is a note off here, also with a velocity.
                Some(Incoming::Channel { status: 0x90, a, b: 1.. }) => self.press(a, now),
                _ => {}
            }
        }
    }

    fn turn(&mut self, column: usize, row: usize, at: u8, now: Duration) {
        let before = self.state.surface.at[column][row].replace(at).unwrap_or(at);
        let moved = self.hands.moved[column][row].take();
        let param = COLUMN[row];
        let track = Strip::Track(self.state.surface.first() + column as u8);
        let strip = if param.is_shared() { self.state.leader(track) } else { Some(track) };
        let Some((strip, there)) = strip.and_then(|s| Some((s, self.state.strip(s)[param].get()?))) else {
            return;
        };
        let (before, value) = (within(param, before), within(param, at));
        // One that gave the recorder its value stands at it, so it goes on.
        if !takes_over(moved.map(|moved| now - moved), before, value, there) {
            return;
        }
        if value == there || self.ask_for(Command::Set { strip, param, value }, now) {
            self.hands.moved[column][row] = Some(now);
        }
    }

    fn press(&mut self, button: u8, now: Duration) {
        if let Some(bank) = BANKS.iter().position(|b| *b == button) {
            if self.state.surface.bank != bank as u8 {
                self.state.surface.bank = bank as u8;
                self.hands.let_go();
            }
            return;
        }
        let Some(lamp) = (0..2 * COLUMNS).find(|lamp| note(*lamp) == button) else { return };
        let track = self.state.surface.first() + (lamp / 2) as u8;
        let state = self.state.strip(Strip::Track(track));
        let commands =
            if lamp % 2 == 0 { state.press_mute(Strip::Track(track)) } else { state.press_arm(track) };
        for command in commands {
            self.ask_for(command, now);
        }
    }

    /// Nobody waits for the answer here, so a refusal goes to the status line.
    fn ask_for(&mut self, command: Command, now: Duration) -> bool {
        let refused = self.command(command, now).err();
        if let Some(why) = refused {
            self.state.notice = why.to_string();
        }
        refused.is_none()
    }

    /// What the mixer has to be told so that its lamps show the recorder's
    /// tracks: whether each is muted and armed, and which bank it works.
    pub fn lamps(&mut self) -> Vec<[u8; 3]> {
        if !self.state.surface.open {
            return Vec::new();
        }
        let first = self.state.surface.first();
        let wanted: [bool; LAMPS] = array::from_fn(|lamp| {
            let strip = Strip::Track(first + (lamp / 2) as u8);
            match lamp.checked_sub(2 * COLUMNS) {
                Some(bank) => bank == usize::from(self.state.surface.bank),
                None if lamp % 2 == 0 => self.state.strip(strip).muted(strip).get() == Some(true),
                None => self.state.strip(strip).track_status() == Some(TrackStatus::Arm),
            }
        });
        let lit = self.hands.lit.replace(wanted);
        let changed = |lamp: &usize| lit.is_none_or(|lit| lit[*lamp] != wanted[*lamp]);
        (0..LAMPS).filter(changed).map(|lamp| [0x90, note(lamp), u8::from(wanted[lamp]) * 127]).collect()
    }
}
