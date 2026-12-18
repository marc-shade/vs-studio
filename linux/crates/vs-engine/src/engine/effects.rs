//! The four effect units: reading them, changing a field, loading another
//! algorithm or patch.

use super::{Ask, Change, Engine, Slot, ms};
use crate::{EffectState, Refusal, Value};
use std::time::Duration;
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
#[derive(Clone, Copy, Debug)]
pub(super) struct UnitBook {
    /// Its registers, as far as they belong to the algorithm shown.
    bytes: [Value; UNIT_LEN as usize],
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
        Self { bytes: [Value::Unknown; _], load: None, loaded: None, due: None, misses: 0, absent: None }
    }
}

impl UnitBook {
    pub(super) fn is_loading(&self) -> bool {
        self.load.is_some()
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
        if bytes.all(|b| matches!(b, Value::Reported(_))) {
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
        self.units[unit as usize].bytes = [Value::Unknown; _];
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
        let field = Algorithm::get(algorithm.into()).and_then(|a| a.fields.get(usize::from(field)));
        let field = field.filter(|f| f.contains(value)).ok_or(Refusal::OutOfRange)?;
        let at = field.pair();
        let book = &mut self.units[unit as usize];
        let pair = field.encode(value, book.pair(at).ok_or(Refusal::ValueUnknown)?);
        for (i, byte) in pair.into_iter().enumerate() {
            book.bytes[usize::from(at) + i] = Value::Sent(byte);
        }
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
            let book = &mut self.units[unit as usize];
            let Some(load) =
                book.load.filter(|_| self.last_write.is_none_or(|at| self.now - at >= super::WRITE_GAP))
            else {
                continue;
            };
            match load {
                Load::Algorithm(number) => out.push(dt1(self.state.device, unit.addr(), &[0, number])),
                Load::Patch(number) => out.extend(unit.patch(number).into_iter().flatten()),
            }
            self.last_write = Some(self.now);
            *book = UnitBook { loaded: Some(self.now), due: Some(self.now + LOADING), ..*book };
            book.load = None;
        }
    }

    pub(super) fn pair_message(&self, unit: Unit, at: u8) -> Option<Vec<u8>> {
        let pair = self.units[unit as usize].pair(at)?;
        Some(dt1(self.state.device, unit.addr().offset(at.into()), &pair))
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
                self.forget_unit(unit);
                let state = self.effect(unit);
                (state.algorithm, state.name) = (Some(algorithm), name);
                let partner = &mut self.units[unit.partner() as usize];
                if other && partner.absent.take().is_some() {
                    partner.due = Some(self.now);
                }
            }
            let book = &mut self.units[unit as usize];
            if book.loaded.is_some() {
                self.state.notice = format!("{unit} now has {}.", self.state.effects[unit as usize].name);
            }
            (book.absent, book.loaded, book.misses) = (None, None, 0);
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
            if change.pending.is_some() || change.sent.is_some_and(|sent| sent >= asked) {
                continue;
            }
            let known = &mut self.units[unit as usize].bytes[at];
            if matches!(known, Value::Sent(wanted) if wanted != value) {
                self.state.notice = format!("The recorder did not accept the change to {unit}.");
            }
            *known = Value::Reported(*value);
            if let Some(change) = self.changes.get_mut(&slot) {
                change.check_due = false;
            }
        }
        self.show_fields(unit);
    }

    /// A unit's settings in the mixer part of the registers.
    pub(super) fn unit_register(&mut self, addr: Addr, value: u8) {
        let Some((unit, param)) = UnitParam::locate(addr) else {
            return;
        };
        let slot = Slot::Unit(unit, param);
        let Change { pending, sent, .. } = self.change(slot);
        let asked = self.outstanding.as_ref().map_or(self.now, |o| o.sent);
        if pending.is_some() || sent.is_some_and(|at| at >= asked) {
            return;
        }
        self.report_unit(unit, param, value);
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
