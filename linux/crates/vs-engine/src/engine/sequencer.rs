//! The sequencer: plays the song along with the recorder, or alone.

use super::{Engine, ms};
use crate::{
    Clock, Playback, Refusal, Song, SongCommand,
    song::{Event, MAX_BARS, MAX_EVENTS, TICKS_PER_BAR, TICKS_PER_BEAT},
};
use std::{collections::BTreeMap, mem, sync::Arc, time::Duration};
use vs_proto::{Incoming, Mmc, Param, Parser, Strip, Unit, UnitParam};

const STEPS_KEPT: usize = 200;
/// After a longer gap, such as a computer that slept, the song goes on from
/// where it was instead of playing everything it missed at once.
const GAP: Duration = ms(500);
/// The recorder's clock has ended when it is silent for this long. At the
/// slowest tempo its ticks are 84 ms apart.
const CLOCK_GONE: Duration = ms(1000);

/// A message of the song, or of the keyboard, for a channel's synthesizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub channel: u8,
    pub message: Vec<u8>,
    /// Not for the recorder, even when nothing else is chosen for the channel:
    /// the keyboard's own notes, and what would change the recorder's settings.
    pub synth_only: bool,
    /// Played on the keyboard just now.
    pub from_keyboard: bool,
}

/// Changes of the same kind in a row are undone together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Tempo,
    Bars,
    Take,
    Other,
}

#[derive(Debug)]
pub(super) struct Sequencer {
    /// The next event to play.
    next: usize,
    /// When a tick was due. The times of all others follow from it.
    origin: (Duration, u32),
    /// The recorder does not run along.
    alone: bool,
    last_clock: Duration,
    /// Keys the song holds down, one bit each.
    sounding: [u128; 16],
    /// Captured keys that are still down, with the tick they were struck at.
    keys: BTreeMap<(u8, u8), u32>,
    keyboard: Parser,
    out: Vec<Played>,
    saved: Arc<Song>,
    undo: Vec<Arc<Song>>,
    redo: Vec<Arc<Song>>,
    last_kind: Option<Kind>,
}

impl Default for Sequencer {
    fn default() -> Self {
        Self {
            next: 0,
            origin: (Duration::ZERO, 0),
            alone: false,
            last_clock: Duration::ZERO,
            sounding: [0; 16],
            keys: BTreeMap::new(),
            keyboard: Parser::default(),
            out: Vec::new(),
            saved: Arc::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_kind: None,
        }
    }
}

/// Whether the recorder takes this message as a change of its mixer or effects.
fn is_for_recorder(status: u8, a: u8) -> bool {
    let channel = status & 15;
    match status & 0xF0 {
        0xB0 => Strip::from_cc(channel, a).is_some() || returns(channel, a).is_some(),
        // A program change loads an effect patch.
        0xC0 => channel < 4,
        _ => false,
    }
}

pub(super) fn returns(channel: u8, cc: u8) -> Option<Unit> {
    Unit::ALL.into_iter().find(|unit| UnitParam::Return.cc(*unit) == Some((channel, cc)))
}

impl Engine {
    /// What the song and the keyboard play since the last call, in order.
    pub fn played(&mut self) -> Vec<Played> {
        mem::take(&mut self.seq.out)
    }

    /// When [`poll`](Self::poll) has the next note to play.
    pub fn next_due(&self) -> Option<Duration> {
        let session = &self.state.session;
        if session.playback != Playback::Playing || self.follows_clock() {
            return None;
        }
        let event = session.song.events().get(self.seq.next).map(|e| e.tick);
        Some(self.time_of(event.unwrap_or(session.song.end()).max(session.position + 1)))
    }

    fn follows_clock(&self) -> bool {
        self.state.session.clock == Clock::Recorder && !self.seq.alone
    }

    fn time_of(&self, tick: u32) -> Duration {
        let (at, from) = self.seq.origin;
        let ticks = u64::from(tick.saturating_sub(from));
        let a_minute = u64::from(self.state.session.song.bpm()) * u64::from(TICKS_PER_BEAT);
        at + Duration::from_nanos(ticks * 60_000_000_000 / a_minute)
    }

    /// Stops the song and releases its keys, before the program ends.
    pub fn silence(&mut self) {
        self.end_song();
    }

    // ---- commands ----

    pub(super) fn song_command(&mut self, command: SongCommand) -> Result<(), Refusal> {
        let stopped = self.state.session.playback == Playback::Stopped;
        let session = &mut self.state.session;
        match command {
            SongCommand::New { confirmed } => self.replace_song(None, Arc::default(), true, confirmed)?,
            SongCommand::Open { name, song, moves, confirmed } => {
                self.replace_song(name, Arc::new(song), moves, confirmed)?;
            }
            SongCommand::Saved { name, revision } => {
                // Changes made while the file was written are not in it.
                if revision == session.revision {
                    self.seq.saved = session.song.clone();
                    session.unsaved = false;
                }
                session.notice = format!("Saved as {name}.");
                session.name = Some(name);
            }
            SongCommand::Tempo { bpm } => {
                // The tick that sounds now stays where it is.
                self.seq.origin = (self.time_of(self.state.session.position), self.state.session.position);
                self.change_song(Kind::Tempo, |song| song.set_bpm(bpm)).ok_or(Refusal::OutOfRange)?;
            }
            SongCommand::Bars { bars } => {
                if !stopped {
                    return Err(Refusal::SongPlays);
                }
                let cut =
                    session.song.events().last().is_some_and(|e| e.tick >= u32::from(bars) * TICKS_PER_BAR);
                if cut && bars > 0 {
                    return Err(Refusal::BarInUse);
                }
                self.change_song(Kind::Bars, |song| song.set_bars(bars)).ok_or(Refusal::OutOfRange)?;
            }
            SongCommand::Loop { on } => session.looping = on,
            SongCommand::Moves { on } => session.moves = on,
            SongCommand::Capture { on } => {
                if !on {
                    self.close_take();
                }
                self.state.session.capture = on;
            }
            SongCommand::Clock { source } => {
                if !stopped {
                    return Err(Refusal::SongPlays);
                }
                session.clock = source;
            }
            SongCommand::Locate { tick } => {
                if tick >= session.song.end() {
                    return Err(Refusal::OutOfRange);
                }
                if stopped {
                    session.position = tick;
                } else if self.seq.alone {
                    self.run_from(tick, self.now);
                } else {
                    // The recorder cannot follow, so both stop.
                    self.transport(Mmc::Stop);
                    self.state.session.position = tick;
                }
            }
            SongCommand::Play => {
                if stopped {
                    self.seq.alone = true;
                    self.state.session.notice = "The song plays without the recorder.".into();
                    self.run_from(self.state.session.position, self.now);
                }
            }
            SongCommand::Stop => self.end_song(),
            SongCommand::Notes { remove, add } => {
                let notes = move |song: &mut Song| {
                    remove.iter().all(|note| song.remove(note)) && add.iter().all(|note| song.add(note))
                };
                self.change_song(Kind::Other, notes).ok_or(Refusal::NoSuchNote)?;
            }
            SongCommand::Paste { bar, clip } => {
                if !session.song.is_bar_empty(bar) {
                    return Err(Refusal::BarInUse);
                }
                self.change_song(Kind::Other, |song| song.paste_bar(bar, &clip))
                    .ok_or(Refusal::OutOfRange)?;
            }
            SongCommand::ClearBar { bar } => {
                if bar >= session.song.bars() {
                    return Err(Refusal::OutOfRange);
                }
                let clear = |song: &mut Song| {
                    song.clear_bar(bar);
                    true
                };
                self.change_song(Kind::Other, clear);
            }
            SongCommand::Undo => self.step_back(true)?,
            SongCommand::Redo => self.step_back(false)?,
        }
        Ok(())
    }

    fn replace_song(
        &mut self,
        name: Option<String>,
        song: Arc<Song>,
        moves: bool,
        confirmed: bool,
    ) -> Result<(), Refusal> {
        let session = &mut self.state.session;
        if session.playback != Playback::Stopped {
            return Err(Refusal::SongPlays);
        }
        if session.unsaved && !confirmed {
            return Err(Refusal::SongUnsaved);
        }
        session.notice = name.as_ref().map_or("New song.".into(), |name| format!("Opened {name}."));
        (session.name, session.moves, session.position) = (name, moves, 0);
        self.seq.saved = song.clone();
        self.seq.undo.clear();
        self.seq.redo.clear();
        self.put_song(song);
        Ok(())
    }

    /// Shows another version of the song.
    fn put_song(&mut self, song: Arc<Song>) {
        let session = &mut self.state.session;
        session.position = session.position.min(song.end() - 1);
        session.song = song;
        session.revision += 1;
        session.unsaved = session.song != self.seq.saved;
        session.can_undo = !self.seq.undo.is_empty();
        session.can_redo = !self.seq.redo.is_empty();
        self.seq.last_kind = None;
        if session.playback == Playback::Playing {
            self.seq.next = session.song.lower(session.position + 1);
        }
    }

    /// `None`, and the song as it was, when `change` returns false.
    fn change_song(&mut self, kind: Kind, change: impl FnOnce(&mut Song) -> bool) -> Option<()> {
        let before = self.state.session.song.clone();
        let mut song = (*before).clone();
        if !change(&mut song) {
            return None;
        }
        if kind == Kind::Other {
            // Their releases may be gone now.
            self.release_sounding();
        }
        if song != *before {
            self.keep(kind, before);
            self.put_song(Arc::new(song));
            self.seq.last_kind = Some(kind);
        }
        Some(())
    }

    /// Remembers the song from before a change.
    fn keep(&mut self, kind: Kind, before: Arc<Song>) {
        self.seq.redo.clear();
        if kind != Kind::Other && self.seq.last_kind == Some(kind) {
            return;
        }
        if self.seq.undo.len() == STEPS_KEPT {
            self.seq.undo.remove(0);
        }
        self.seq.undo.push(before);
    }

    fn step_back(&mut self, back: bool) -> Result<(), Refusal> {
        let seq = &mut self.seq;
        let (from, to) = if back { (&mut seq.undo, &mut seq.redo) } else { (&mut seq.redo, &mut seq.undo) };
        let song = from.pop().ok_or(Refusal::NothingToUndo)?;
        to.push(self.state.session.song.clone());
        self.seq.origin = (self.time_of(self.state.session.position), self.state.session.position);
        self.seq.keys.clear();
        self.release_sounding();
        self.put_song(song);
        Ok(())
    }

    // ---- playing ----

    /// The recorder was told to play or record.
    pub(super) fn song_starts(&mut self) {
        if self.state.session.playback != Playback::Stopped {
            self.seq.alone = false;
            return;
        }
        self.seq.alone = false;
        if self.state.session.clock == Clock::Recorder {
            self.state.session.playback = Playback::Waiting;
        } else {
            self.run_from(self.state.session.position, self.now);
        }
    }

    /// Clock messages from the recorder.
    pub(super) fn clock(&mut self, message: &Incoming) {
        if self.state.session.clock != Clock::Recorder {
            return;
        }
        let playing = self.state.session.playback == Playback::Playing;
        match message {
            Incoming::Start | Incoming::Continue => {
                self.seq.alone = false;
                self.seq.last_clock = self.now;
                let from = if *message == Incoming::Start { 0 } else { self.state.session.position };
                self.run_from(from, self.now);
            }
            Incoming::Clock if playing && !self.seq.alone => {
                self.seq.last_clock = self.now;
                self.step(self.now);
            }
            Incoming::SongPosition(sixteenths) if !playing => {
                let tick = u32::from(*sixteenths) * 6;
                if tick < self.state.session.song.end() {
                    self.state.session.position = tick;
                }
            }
            _ => {}
        }
    }

    /// The recorder stopped by itself.
    pub(super) fn recorder_stopped(&mut self) {
        if !self.seq.alone {
            self.end_song();
        }
    }

    /// The recorder's port went away.
    pub(super) fn recorder_lost(&mut self) {
        if self.follows_clock() {
            self.end_song();
        }
        self.seq.alone = true;
    }

    pub(super) fn end_song(&mut self) {
        self.release_keys();
        self.state.session.playback = Playback::Stopped;
        self.seq.alone = false;
    }

    fn run_from(&mut self, tick: u32, at: Duration) {
        self.release_keys();
        self.seq.next = self.state.session.song.lower(tick);
        self.seq.origin = (at, tick);
        self.state.session.position = tick;
        self.state.session.playback = Playback::Playing;
        self.play_due();
    }

    /// Plays what came due until now.
    pub(super) fn run_song(&mut self) {
        if self.state.session.playback != Playback::Playing {
            return;
        }
        if self.follows_clock() {
            if self.now - self.seq.last_clock > CLOCK_GONE {
                self.end_song();
                self.state.session.notice = "The recorder's clock ended, so the song stopped.".into();
            }
            return;
        }
        let late = self.now.saturating_sub(self.time_of(self.state.session.position + 1));
        if late > GAP {
            self.seq.origin.0 += late;
        }
        while self.state.session.playback == Playback::Playing {
            let at = self.time_of(self.state.session.position + 1);
            if at > self.now {
                break;
            }
            self.step(at);
        }
    }

    /// One tick on.
    fn step(&mut self, at: Duration) {
        let session = &self.state.session;
        if session.position + 1 >= session.song.end() {
            if session.looping {
                return self.run_from(0, at);
            }
            if session.capture {
                if !self.one_more_bar() {
                    self.end_song();
                    self.state.session.notice = "The song has its full length, so it stopped.".into();
                    return;
                }
            } else if session.song.events().is_empty() {
                self.seq.origin = (at, 0);
                self.state.session.position = 0;
                return;
            } else {
                // A recording goes on until someone stops it.
                if !self.seq.alone && !self.state.record.is_on() {
                    self.transport(Mmc::Stop);
                }
                self.end_song();
                self.state.session.position = 0;
                self.state.session.notice = "The song ended.".into();
                return;
            }
        }
        self.state.session.position += 1;
        self.play_due();
    }

    fn play_due(&mut self) {
        let position = self.state.session.position;
        while let Some(event) =
            self.state.session.song.events().get(self.seq.next).copied().filter(|e| e.tick <= position)
        {
            self.seq.next += 1;
            self.play(event);
        }
    }

    fn play(&mut self, event: Event) {
        let Event { status, a, b, .. } = event;
        let channel = event.channel();
        let for_recorder = is_for_recorder(status, a);
        if for_recorder && status & 0xF0 == 0xB0 && self.state.session.moves {
            // Nothing to move while the recorder is away or still being read.
            let _ = match (returns(channel, a), Strip::from_cc(channel, a)) {
                (Some(unit), _) => self.set_unit(unit, UnitParam::Return, b),
                // A song never arms a track.
                (_, Some((strip, param))) if param != Param::Status => {
                    // Other programs use 0 for a pan to the far left.
                    let (low, high) = param.range().into_inner();
                    self.set(strip, param, b.clamp(low, high))
                }
                _ => Ok(()),
            };
            return;
        }
        if let Some((key, velocity)) = event.key() {
            let keys = &mut self.seq.sounding[usize::from(channel)];
            *keys = *keys & !(1 << key) | u128::from(velocity > 0) << key;
        }
        let synth_only = for_recorder && !self.state.session.moves;
        self.seq.out.push(Played { channel, message: event.message(), synth_only, from_keyboard: false });
    }

    fn release_sounding(&mut self) {
        for (channel, keys) in (0..).zip(mem::take(&mut self.seq.sounding)) {
            for key in (0..128).filter(|key| keys >> key & 1 == 1) {
                let message = vec![0x80 | channel, key, 0];
                self.seq.out.push(Played { channel, message, synth_only: false, from_keyboard: false });
            }
        }
    }

    fn release_keys(&mut self) {
        self.release_sounding();
        self.close_take();
    }

    // ---- capture ----

    /// Bytes from a keyboard on a port of its own.
    pub fn keyboard(&mut self, bytes: &[u8], now: Duration) {
        self.now = now;
        for byte in bytes {
            let Some(Incoming::Channel { status, a, b }) = self.seq.keyboard.feed(*byte) else { continue };
            let message = Event { tick: 0, status, a, b }.message();
            self.seq.out.push(Played {
                channel: status & 15,
                message,
                synth_only: true,
                from_keyboard: true,
            });
            // Its volume pedal is not the recorder's fader.
            if !(self.state.session.moves && is_for_recorder(status, a)) {
                self.capture(status, a, b);
            }
        }
    }

    /// A change of the recorder's mixer, made here or on the recorder.
    pub(super) fn capture_move(&mut self, status: u8, a: u8, b: u8) {
        let arms = matches!(Strip::from_cc(status & 15, a), Some((_, Param::Status)));
        if self.state.session.moves && !arms {
            self.capture(status, a, b);
        }
    }

    /// Puts a message into the song at the place that plays now.
    pub(super) fn capture(&mut self, status: u8, a: u8, b: u8) {
        let session = &self.state.session;
        if !session.capture || session.playback != Playback::Playing {
            return;
        }
        let mut event = Event { tick: session.position, status, a, b };
        let channel = event.channel();
        if let Some((key, 0)) = event.key() {
            // A key that was already down when the take began has no start here.
            let Some(struck) = self.seq.keys.remove(&(channel, key)) else { return };
            // A short stroke must not end at the moment it begins.
            if struck == event.tick && event.tick + 1 < session.song.end() {
                event.tick += 1;
            }
        }
        // Room for the releases that are still to come.
        if session.song.events().len() + self.seq.keys.len() + 2 > MAX_EVENTS {
            self.close_take();
            self.state.session.capture = false;
            self.state.session.notice = "The song is full, so capture is off.".into();
            return;
        }
        self.take(|song| {
            if status & 0xF0 == 0xB0 {
                song.replace_control(event);
            } else {
                song.insert(event);
            }
        });
        if let Some((key, 1..)) = event.key() {
            self.seq.keys.insert((channel, key), event.tick);
        }
    }

    /// Changes the song as part of the take that is being captured.
    fn take(&mut self, change: impl FnOnce(&mut Song)) {
        if self.seq.last_kind != Some(Kind::Take) {
            let before = self.state.session.song.clone();
            self.keep(Kind::Take, before);
        }
        let session = &mut self.state.session;
        change(Arc::make_mut(&mut session.song));
        session.revision += 1;
        (session.unsaved, session.can_undo, session.can_redo) = (true, true, false);
        self.seq.last_kind = Some(Kind::Take);
        self.seq.next = session.song.lower(session.position + 1);
    }

    fn one_more_bar(&mut self) -> bool {
        let bars = self.state.session.song.bars() + 1;
        let room = bars <= MAX_BARS;
        if room {
            self.take(|song| _ = song.set_bars(bars));
        }
        room
    }

    /// Releases the captured keys that are still down, in the song.
    fn close_take(&mut self) {
        let tick = self.state.session.position;
        for (channel, key) in mem::take(&mut self.seq.keys).into_keys() {
            self.take(|song| _ = song.insert(Event { tick, status: 0x80 | channel, a: key, b: 0 }));
        }
        if self.seq.last_kind == Some(Kind::Take) {
            // The next take is undone by itself.
            self.seq.last_kind = None;
        }
    }

    /// For a fresh engine after the recorder was lost: the song stays.
    pub(super) fn keep_song(&mut self, fresh: &mut Self) {
        fresh.state.session = mem::take(&mut self.state.session);
        fresh.state.ports = mem::take(&mut self.state.ports);
        fresh.seq = mem::take(&mut self.seq);
    }
}
