//! The four effect units: reading them, changing a field, loading another
//! algorithm or patch.

use super::{Ask, Engine, Slot, ms};
use crate::{EffectState, Refusal, Value};
use std::{collections::BTreeMap, time::Duration};
use vs_proto::{Addr, Algorithm, Field, HEADER_LEN, UNIT_LEN, Unit, UnitParam, dt1};

/// A unit is read again this long after it was told to load something, and
/// this often while it does not answer because of that.
const LOADING: Duration = ms(500);
/// For how long not answering is put down to loading.
const LOAD_TIME: Duration = ms(10_000);
/// Reads that may stay without an answer before a unit counts as absent.
const MISSES: u8 = 2;
/// A unit that does not answer is tried again after this, while the recorder
/// stands still. It can be missing, or lent to the unit before it.
const ABSENT: Duration = ms(60_000);
/// Changes of fields that follow each other within this time are one gesture.
/// The unit is read before the first one and then this often: someone may
/// have loaded another algorithm on the recorder.
const GESTURE: Duration = ms(1000);

pub(super) const fn read_unit(unit: Unit) -> Ask {
    Ask::Data { addr: unit.addr(), count: UNIT_LEN }
}

/// Return level of every unit, and what lies between them.
pub(super) const RETURNS: Ask = Ask::Data { addr: UnitParam::Return.address(Unit::Fx1), count: 3 * 0x16 + 1 };
/// Master inserts, up to [`vs_proto::EQ_MODE`].
pub(super) const INSERTS: Ask = Ask::Data { addr: UnitParam::Insert.address(Unit::Fx1), count: 33 };

#[derive(Clone, Copy, Debug)]
pub(super) enum Load {
    Algorithm(u8),
    Patch(u16),
}

/// What the engine keeps about one unit, beside its [`EffectState`].
#[derive(Clone, Debug)]
pub(super) struct UnitBook {
    /// Its registers, as far as they belong to the algorithm shown.
    bytes: [Value; UNIT_LEN as usize],
    /// Values to be sent, by the number of their field.
    wanted: BTreeMap<u8, i16>,
    /// When the present gesture began, and when its last change was made.
    gesture: Option<(Duration, Duration)>,
    /// When the last full answer was asked for.
    read: Option<Duration>,
    load: Option<Load>,
    loaded: Option<Duration>,
    /// When to read it again, out of turn.
    due: Option<Duration>,
    /// Reads in a row without an answer, and when that was taken for an answer.
    misses: u8,
    absent: Option<Duration>,
}

impl Default for UnitBook {
    fn default() -> Self {
        Self {
            bytes: [Value::Unknown; _],
            wanted: BTreeMap::new(),
            gesture: None,
            read: None,
            load: None,
            loaded: None,
            due: None,
            misses: 0,
            absent: None,
        }
    }
}

impl UnitBook {
    pub(super) fn is_loading(&self) -> bool {
        self.load.is_some()
    }

    fn want(&mut self, at: u8, pair: [u8; 2]) {
        for (i, byte) in pair.into_iter().enumerate() {
            self.bytes[usize::from(at) + i] = Value::Sent(byte);
        }
    }

    fn pair(&self, at: u8) -> Option<[u8; 2]> {
        Some([self.bytes[usize::from(at)].get()?, self.bytes[usize::from(at) + 1].get()?])
    }

    fn value(&self, field: &Field) -> Value<i16> {
        let Some(pair) = self.pair(field.pair()) else {
            return Value::Unknown;
        };
        let first = usize::from(field.address);
        let mut bytes = self.bytes[first..first + usize::from(field.width)].iter();
        let value = field.decode(pair);
        if field.contains(value) && bytes.all(|b| matches!(b, Value::Reported(_))) {
            Value::Reported(value)
        } else {
            Value::Sent(value)
        }
    }
}

impl Engine {
    fn effect(&mut self, unit: Unit) -> &mut EffectState {
        &mut self.state.effects[unit as usize]
    }

    /// Works out the fields from the registers.
    fn show_fields(&mut self, unit: Unit) {
        let book = &self.units[unit as usize];
        let state = &mut self.state.effects[unit as usize];
        let algorithm = state.algorithm.and_then(Algorithm::get);
        state.values = algorithm.map_or(Vec::new(), |a| a.fields.iter().map(|f| book.value(f)).collect());
    }

    fn forget_unit(&mut self, unit: Unit) {
        let book = &mut self.units[unit as usize];
        book.bytes = [Value::Unknown; _];
        book.wanted.clear();
        (book.gesture, book.read) = (None, None);
        self.changes.retain(|slot, _| !matches!(slot, Slot::Pair(of, _) if *of == unit));
        let state = self.effect(unit);
        (state.algorithm, state.silent) = (None, false);
        state.name.clear();
        state.values.clear();
    }

    pub(super) fn set_field(
        &mut self,
        unit: Unit,
        algorithm: u8,
        field: u8,
        value: i16,
    ) -> Result<(), Refusal> {
        let state = &self.state.effects[unit as usize];
        if state.algorithm.is_none() {
            return Err(Refusal::ValueUnknown);
        }
        if state.algorithm != Some(algorithm.into()) {
            return Err(Refusal::OtherAlgorithm);
        }
        let number = field;
        let field = Algorithm::get(algorithm.into()).and_then(|a| a.fields.get(usize::from(number)));
        let field = field.filter(|f| f.contains(value)).ok_or(Refusal::OutOfRange)?;
        let at = field.pair();
        let book = &mut self.units[unit as usize];
        let pair = book.pair(at).ok_or(Refusal::ValueUnknown)?;
        book.want(at, field.encode(value, pair));
        book.wanted.insert(number, value);
        let began = book.gesture.filter(|(_, last)| self.now - *last < GESTURE).map_or(self.now, |g| g.0);
        book.gesture = Some((began, self.now));
        let change = self.changes.entry(Slot::Pair(unit, at)).or_default();
        // The bytes themselves are sent from the registers.
        (change.pending, change.check_due) = (Some(0), false);
        self.show_fields(unit);
        Ok(())
    }

    pub(super) fn set_unit(&mut self, unit: Unit, param: UnitParam, value: u8) -> Result<(), Refusal> {
        if value > param.high() {
            return Err(Refusal::OutOfRange);
        }
        let known = &mut self.effect(unit)[param];
        if *known == Value::Unknown {
            return Err(Refusal::ValueUnknown);
        }
        *known = Value::Sent(value);
        let change = self.changes.entry(Slot::Unit(unit, param)).or_default();
        (change.pending, change.check_due) = (Some(value), false);
        Ok(())
    }

    pub(super) fn load(&mut self, unit: Unit, load: Load, confirmed: bool) -> Result<(), Refusal> {
        if !self.state.at_rest() {
            return Err(Refusal::NotStopped);
        }
        match load {
            Load::Algorithm(number) if usize::from(number) >= Algorithm::all().len() => {
                return Err(Refusal::OutOfRange);
            }
            Load::Algorithm(number) if !unit.can_run(number) => return Err(Refusal::OtherUnit),
            Load::Patch(number) if unit.patch(number).is_none() => return Err(Refusal::OutOfRange),
            _ => {}
        }
        if !confirmed {
            return Err(Refusal::NeedsConfirmation);
        }
        self.forget_unit(unit);
        self.units[unit as usize] = UnitBook { load: Some(load), ..UnitBook::default() };
        self.state.notice = match load {
            Load::Algorithm(_) => format!("Loading another algorithm into {unit}."),
            Load::Patch(number) => format!("Loading patch {number} into {unit}."),
        };
        Ok(())
    }

    pub(super) fn send_loads(&mut self, out: &mut Vec<Vec<u8>>) {
        for unit in Unit::ALL {
            let Some(load) = self.units[unit as usize].load.filter(|_| self.may_write()) else {
                continue;
            };
            let at_rest = self.state.at_rest();
            let book = &mut self.units[unit as usize];
            if !at_rest {
                (book.load, book.due) = (None, Some(self.now));
                self.state.notice =
                    format!("The recorder does not stand still. Nothing was loaded into {unit}.");
                continue;
            }
            match load {
                Load::Algorithm(number) => out.push(dt1(self.state.device, unit.addr(), &[0, number])),
                Load::Patch(number) => out.extend(unit.patch(number).into_iter().flatten()),
            }
            self.last_write = Some(self.now);
            (book.load, book.loaded, book.due) = (None, Some(self.now), Some(self.now + LOADING));
        }
    }

    pub(super) fn pair_message(&self, unit: Unit, at: u8) -> Option<Vec<u8>> {
        let pair = self.units[unit as usize].pair(at)?;
        Some(dt1(self.state.device, unit.addr().offset(at.into()), &pair))
    }

    /// Whether the unit was read since the gesture began, and lately.
    pub(super) fn may_send_fields(&self, unit: Unit) -> bool {
        let book = &self.units[unit as usize];
        let (Some(read), Some((began, _))) = (book.read, book.gesture) else {
            return false;
        };
        read >= began && self.now - read < GESTURE
    }

    pub(super) fn fields_sent(&mut self, unit: Unit, at: u8) {
        let Some(algorithm) = self.state.effects[unit as usize].algorithm.and_then(Algorithm::get) else {
            return;
        };
        let there = |number: &u8| algorithm.fields[usize::from(*number)].pair() == at;
        self.units[unit as usize].wanted.retain(|number, _| !there(number));
    }

    /// Reads the units whose fields are about to be changed.
    pub(super) fn read_wanted_units(&mut self) {
        for unit in Unit::ALL {
            let read = read_unit(unit);
            let book = &self.units[unit as usize];
            let soon = book.due.is_some() || self.outstanding.as_ref().is_some_and(|o| o.ask == read);
            if !book.wanted.is_empty() && !self.may_send_fields(unit) && !soon {
                self.asks.retain(|ask| *ask != read);
                self.asks.push_front(read);
            }
        }
    }

    /// Reads the units that are due out of turn.
    pub(super) fn read_due_units(&mut self) {
        for unit in Unit::ALL {
            let book = &mut self.units[unit as usize];
            if book.due.is_some_and(|at| self.now >= at) {
                book.due = None;
                self.ask(read_unit(unit));
            }
        }
    }

    /// Whether a read makes sense now. Not all units exist all the time.
    pub(super) fn worth_asking(&self, ask: Ask) -> bool {
        let Some(unit) = Unit::ALL.into_iter().find(|unit| ask == read_unit(*unit)) else {
            return true;
        };
        let book = &self.units[unit as usize];
        let wait = book.absent.is_some_and(|at| self.now - at < ABSENT || !self.state.at_rest());
        !(wait || book.is_loading() || book.due.is_some())
    }

    /// True if this read was about a unit, which can be missing without
    /// anything being wrong with the connection.
    pub(super) fn unit_unanswered(&mut self, ask: Ask) -> bool {
        let Some((unit, _)) = ask.start().and_then(Unit::locate) else {
            return false;
        };
        let book = &mut self.units[unit as usize];
        book.misses += 1;
        if book.misses < MISSES || book.loaded.is_some_and(|at| self.now - at < LOAD_TIME) {
            book.due = Some(self.now + LOADING);
            book.bytes = book.bytes.map(Value::in_doubt);
            self.show_fields(unit);
            return true;
        }
        self.forget_unit(unit);
        self.units[unit as usize].absent = Some(self.now);
        self.effect(unit).silent = true;
        true
    }

    pub(super) fn unit_reply(&mut self, unit: Unit, offset: u8, data: &[u8]) {
        let asked = self.outstanding.as_ref().map_or(self.now, |o| o.sent);
        let book = &self.units[unit as usize];
        if book.is_loading() || book.loaded.is_some_and(|at| at >= asked) {
            return; // From before it was told to load something.
        }
        if let (0, Some((header, _))) = (offset, data.split_first_chunk::<{ HEADER_LEN as usize }>()) {
            let algorithm = u16::from(header[0]) << 7 | u16::from(header[1]);
            let shown = |c: &u8| if (0x20..0x7F).contains(c) { char::from(*c) } else { ' ' };
            let name: String = header[2..].iter().map(shown).collect();
            let name = name.trim_end().to_owned();
            let state = self.effect(unit);
            if state.algorithm != Some(algorithm) || state.name != name {
                // Changes not sent yet were meant for what was there before.
                let other = state.algorithm != Some(algorithm);
                let known = state.algorithm.is_some() || self.units[unit as usize].loaded.is_some();
                let dropped = !self.units[unit as usize].wanted.is_empty();
                self.forget_unit(unit);
                let state = self.effect(unit);
                (state.algorithm, state.name) = (Some(algorithm), name);
                let partner = &mut self.units[unit.partner() as usize];
                // Some algorithms take the unit beside them.
                if other && (partner.absent.take().is_some() || known) {
                    partner.due = Some(self.now);
                }
                if dropped {
                    self.state.notice = format!("{unit} has another effect now. The change was not made.");
                }
            }
            let book = &mut self.units[unit as usize];
            if book.loaded.is_some() {
                self.state.notice = format!("{unit} now has {}.", self.state.effects[unit as usize].name);
            }
            (book.absent, book.loaded, book.misses) = (None, None, 0);
            if data.len() == usize::from(UNIT_LEN) {
                book.read = Some(asked);
            }
        }
        if self.effect(unit).algorithm.is_none() {
            return;
        }
        for (i, value) in data.iter().enumerate() {
            let at = usize::from(offset) + i;
            if at < usize::from(HEADER_LEN) || at >= usize::from(UNIT_LEN) {
                continue;
            }
            let slot = Slot::Pair(unit, at as u8 & !1);
            let change = self.change(slot);
            let known = &mut self.units[unit as usize].bytes[at];
            if change.pending.is_some() {
                // The wanted values are put on top of this below.
                *known = Value::Sent(*value);
                continue;
            }
            if change.sent.is_some_and(|sent| sent >= asked) {
                continue;
            }
            if matches!(known, Value::Sent(wanted) if wanted != value) {
                self.state.notice = format!("The recorder did not accept the change to {unit}.");
            }
            *known = Value::Reported(*value);
            if let Some(change) = self.changes.get_mut(&slot) {
                change.check_due = false;
            }
        }
        self.put_wanted(unit);
        self.show_fields(unit);
    }

    /// Puts the values still to be sent over the ones that were read.
    fn put_wanted(&mut self, unit: Unit) {
        let Some(algorithm) = self.state.effects[unit as usize].algorithm.and_then(Algorithm::get) else {
            return;
        };
        let book = &mut self.units[unit as usize];
        for (number, value) in book.wanted.clone() {
            let field = &algorithm.fields[usize::from(number)];
            if let Some(pair) = book.pair(field.pair()) {
                book.want(field.pair(), field.encode(value, pair));
            }
        }
    }

    /// A unit's settings in the mixer part of the registers.
    pub(super) fn unit_register(&mut self, addr: Addr, value: u8) {
        let Some((unit, param)) = UnitParam::locate(addr) else {
            return;
        };
        let slot = Slot::Unit(unit, param);
        if !self.is_out_of_date(slot) {
            self.report_unit(unit, param, value);
        }
    }

    pub(super) fn report_unit(&mut self, unit: Unit, param: UnitParam, value: u8) {
        let known = &mut self.effect(unit)[param];
        let before = *known;
        *known = if value <= param.high() { Value::Reported(value) } else { before.in_doubt() };
        if matches!(before, Value::Sent(wanted) if wanted != value) {
            self.state.notice = format!("The recorder did not accept the change to {unit}.");
        }
        if let Some(change) = self.changes.get_mut(&Slot::Unit(unit, param)) {
            change.check_due = false;
        }
    }

    pub(super) fn forget_effects(&mut self) {
        self.state.effects = Default::default();
        self.units = Default::default();
    }

    /// Units that did not answer are asked again with everything else.
    pub(super) fn look_for_units(&mut self) {
        for book in &mut self.units {
            (book.absent, book.misses) = (None, 0);
        }
    }
}
