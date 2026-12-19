//! The sequencer: plays the song along with the recorder, or alone.

use super::{Engine, ms};
use crate::{
    Clock, Keys, Playback, Refusal, Session, Song, SongCommand,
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
    /// The release of a key or pedal that the song does not hold down. The
    /// Atari plays it as it stands in the song, but it ends nothing the song
    /// struck, so it is for nobody: where the song's channel went since, it
    /// would end a key struck on the keyboard.
    pub ends_nothing: bool,
}

/// A captured key that is still down. Its release is in the song already, at
/// the place that plays, so that the song has whole notes all the time: what
/// is saved or undone meanwhile has no strike without its release.
#[derive(Clone, Copy, Debug)]
struct Held {
    struck: u32,
    /// Where its release is now.
    until: u32,
}

/// The release of a captured key that is still down, where the song has it.
const fn release(channel: u8, key: u8, tick: u32) -> Event {
    Event { tick, status: 0x80 | channel, a: key, b: 0 }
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
    /// The keyboard has a port of its own, so what comes from the recorder's
    /// port is not played on it.
    apart: bool,
    last_clock: Duration,
    /// Keys and pedals the song holds down.
    sounding: Keys,
    /// Captured keys that are still down, in the order they were struck.
    keys: BTreeMap<(u8, u8), Vec<Held>>,
    /// Captured events that lie ahead of the place that plays. The keyboard
    /// sounded them already, so the song leaves them out once.
    ahead: Vec<Event>,
    /// Keys and pedals that are down on the keyboard.
    held: Keys,
    /// The first revision of the song that is open now.
    since: u64,
    keyboard: Parser,
    out: Vec<Played>,
    /// The song as its file has it. `None` when a file was written of a
    /// version that is not on view any more.
    /// With whether it may move the mixer, which the file has too.
    saved: Option<(Arc<Song>, bool)>,
    undo: Vec<Arc<Song>>,
    redo: Vec<Arc<Song>>,
    last_kind: Option<Kind>,
}

impl Sequencer {
    /// Whether the file has the song as it is now.
    fn is_saved(&self, session: &Session) -> bool {
        self.saved.as_ref().is_some_and(|(song, moves)| *song == session.song && *moves == session.moves)
    }
}

impl Default for Sequencer {
    fn default() -> Self {
        Self {
            next: 0,
            origin: (Duration::ZERO, 0),
            alone: false,
            apart: false,
            last_clock: Duration::ZERO,
            sounding: Keys::default(),
            keys: BTreeMap::new(),
            ahead: Vec::new(),
            held: Keys::default(),
            since: 0,
            keyboard: Parser::default(),
            out: Vec::new(),
            saved: Some((Arc::default(), true)),
            undo: Vec::new(),
            redo: Vec::new(),
            last_kind: None,
        }
    }
}

/// Whether the message chooses a sound: a program change, or the bank for
/// the next one from controllers 0 and 32. At one on its first four channels
/// the recorder loads an effect patch. What it does with one on the others is
/// not known, so none goes there either.
fn loads_sound(status: u8, a: u8) -> bool {
    match status & 0xF0 {
        0xB0 => matches!(a, 0 | 32),
        0xC0 => true,
        _ => false,
    }
}

/// A song never loads a sound into the recorder, and its mixer moves go
/// there another way or not at all.
fn is_synth_only(status: u8, a: u8) -> bool {
    moves_mixer(status, a) || loads_sound(status, a)
}

/// Whether the recorder takes this message as a move of its mixer.
fn moves_mixer(status: u8, a: u8) -> bool {
    let channel = status & 15;
    status & 0xF0 == 0xB0
        && !loads_sound(status, a)
        && (Strip::from_cc(channel, a).is_some() || returns(channel, a).is_some())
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
                if revision < self.seq.since {
                    // The file of a song that was replaced meanwhile says
                    // nothing about this one, unless it is this one's file.
                    if session.name.as_ref() == Some(&name) {
                        self.seq.saved = None;
                        session.unsaved = true;
                        session.notice = format!(
                            "The file {name} was written with an older song. Save again to keep this one."
                        );
                    }
                    return Ok(());
                }
                if revision == session.revision {
                    self.seq.saved = Some((session.song.clone(), session.moves));
                    session.unsaved = false;
                } else {
                    // Changes made while the file was written are not in it,
                    // and what it holds is not on view any more.
                    self.seq.saved = None;
                    session.unsaved = true;
                }
                session.notice = format!("Saved as {name}.");
                session.name = Some(name);
                // What is undone next is not what the file has.
                self.seq.last_kind = None;
            }
            SongCommand::Tempo { bpm } => {
                let old = session.song.bpm();
                let began = self.time_of(self.state.session.position);
                self.change_song(Kind::Tempo, |song| song.set_bpm(bpm)).ok_or(Refusal::OutOfRange)?;
                // The tick that sounds now stays where it is, and as much of
                // it has passed as before.
                self.seq.origin = (self.since_tick(began, old), self.state.session.position);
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
            SongCommand::Moves { on } if on == session.moves => {}
            SongCommand::Moves { on } => {
                // The file says this too, so it is a change of the song.
                session.moves = on;
                session.revision += 1;
                session.unsaved = !self.seq.is_saved(session);
            }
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
                } else if self.state.record.is_on() {
                    // Stopping the recorder would end the take.
                    return Err(Refusal::Recording);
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
                self.change_song(Kind::Other, |song| song.edit(&remove, &add)).ok_or(Refusal::NoSuchNote)?;
            }
            SongCommand::Paste { bar, mut clip } => {
                if !session.song.is_bar_empty(bar) {
                    return Err(Refusal::BarInUse);
                }
                // Where it is from they were meant for a synthesizer.
                let foreign = session.moves && !clip.moves();
                let dropped = foreign && clip.drop_events(|e| moves_mixer(e.status, e.a));
                self.change_song(Kind::Other, |song| song.paste_bar(bar, &clip))
                    .ok_or(Refusal::OutOfRange)?;
                if dropped {
                    self.state.session.notice =
                        "Pasted without the controllers that would move the recorder's mixer.".into();
                }
            }
            SongCommand::ClearBar { bar } => {
                if bar >= session.song.bars() {
                    return Err(Refusal::OutOfRange);
                }
                self.change_song(Kind::Other, |song| song.clear_bar(bar)).ok_or(Refusal::SongFull)?;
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
        self.seq.saved = Some((song.clone(), moves));
        self.seq.undo.clear();
        self.seq.redo.clear();
        self.put_song(song);
        self.seq.since = self.state.session.revision;
        Ok(())
    }

    /// Shows another version of the song.
    fn put_song(&mut self, song: Arc<Song>) {
        let session = &mut self.state.session;
        session.position = session.position.min(song.end() - 1);
        session.song = song;
        session.revision += 1;
        session.unsaved = !self.seq.is_saved(session);
        session.can_undo = !self.seq.undo.is_empty();
        session.can_redo = !self.seq.redo.is_empty();
        self.seq.last_kind = None;
        if session.playback == Playback::Playing {
            self.seq.next = session.song.lower(session.position + 1);
        }
    }

    /// `None`, and the song as it was, when `change` returns false.
    fn change_song(&mut self, kind: Kind, change: impl FnOnce(&mut Song) -> bool) -> Option<()> {
        let mut song = (*self.state.session.song).clone();
        if !change(&mut song) {
            return None;
        }
        if song == *self.state.session.song {
            return Some(());
        }
        let before = self.state.session.song.clone();
        self.keep(kind, before);
        self.put_song(Arc::new(song));
        self.seq.last_kind = Some(kind);
        self.forget_lost_keys();
        self.release_orphans();
        Some(())
    }

    /// When the tick that sounds now began at the song's tempo, so that as
    /// much of it has passed as when it began at `began` at the tempo `old`.
    fn since_tick(&self, began: Duration, old: u16) -> Duration {
        let new = self.state.session.song.bpm();
        let passed = self.now.saturating_sub(began).mul_f64(f64::from(old) / f64::from(new));
        self.now.saturating_sub(passed)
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
        if (if back { &self.seq.undo } else { &self.seq.redo }).is_empty() {
            return Err(Refusal::NothingToUndo);
        }
        // A take is undone with whole notes.
        self.end_held_notes();
        let seq = &mut self.seq;
        let (from, to) = if back { (&mut seq.undo, &mut seq.redo) } else { (&mut seq.redo, &mut seq.undo) };
        let song = from.pop().ok_or(Refusal::NothingToUndo)?;
        to.push(self.state.session.song.clone());
        // The tick that sounds now stays where it is, also in a shorter song,
        // and as much of it has passed as before, also at another tempo.
        let (began, old) = (self.time_of(self.state.session.position), self.state.session.song.bpm());
        self.seq.ahead.clear();
        self.put_song(song);
        self.seq.origin = (self.since_tick(began, old), self.state.session.position);
        self.release_orphans();
        Ok(())
    }

    // ---- playing ----

    /// The recorder was told to play or record.
    pub(super) fn song_starts(&mut self) {
        if self.state.session.playback != Playback::Stopped {
            // Under the recorder's clock, a song that plays by itself goes
            // on so until that clock comes.
            if self.state.session.clock != Clock::Recorder {
                self.seq.alone = false;
            }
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

    /// The recorder stopped answering. A song that waits for its clock would
    /// wait for ever.
    pub(super) fn recorder_silent(&mut self) {
        if self.state.session.playback == Playback::Waiting {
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
        self.seq.ahead.clear();
        self.state.session.playback = Playback::Stopped;
        self.seq.alone = false;
    }

    fn run_from(&mut self, tick: u32, at: Duration) {
        self.release_keys();
        self.start_at(tick, at);
    }

    /// Plays on from a tick, with nothing of the song down.
    fn start_at(&mut self, tick: u32, at: Duration) {
        self.seq.ahead.clear();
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
                // The take goes on in the next pass. Its keys that are still
                // down end here, as on the Atari.
                self.release_sounding();
                self.end_held_notes();
                return self.start_at(0, at);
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
        self.hold_on();
    }

    fn play_due(&mut self) {
        let position = self.state.session.position;
        while let Some(event) =
            self.state.session.song.events().get(self.seq.next).copied().filter(|e| e.tick <= position)
        {
            self.seq.next += 1;
            match self.seq.ahead.iter().position(|ahead| *ahead == event) {
                Some(index) => _ = self.seq.ahead.remove(index),
                None => self.play(event),
            }
        }
        // Whatever it was for, that place is behind now.
        self.seq.ahead.retain(|ahead| ahead.tick > position);
    }

    fn play(&mut self, event: Event) {
        let Event { status, a, b, .. } = event;
        let channel = event.channel();
        let mixer = moves_mixer(status, a);
        if mixer && self.state.session.moves {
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
        let message = event.message();
        let ends_nothing = !self.seq.sounding.follow(&message);
        self.seq.out.push(Played {
            channel,
            message,
            synth_only: is_synth_only(status, a),
            from_keyboard: false,
            ends_nothing,
        });
    }

    /// Ends the keys and pedals that the song holds down.
    fn release_sounding(&mut self) {
        let ends = self.seq.sounding.release(|_| true);
        self.end(ends);
    }

    /// The same for a channel whose synthesizer is about to change. What the
    /// channel played and was not sent yet was meant for the synthesizer it
    /// had, so it is not sent at all, and the keys it struck sound nowhere.
    pub(super) fn release_channel(&mut self, channel: u8) {
        let (unsent, out) = mem::take(&mut self.seq.out).into_iter().partition(|p| p.channel == channel);
        self.seq.out = out;
        for played in unsent.iter().filter(|p: &&Played| !p.from_keyboard) {
            // A strike or a sustain pedal that went down is taken back.
            match played.message[..] {
                [status @ 0x90..=0x9F, key, 1..=127] => _ = self.seq.sounding.follow(&[status, key, 0]),
                [status @ 0xB0..=0xBF, 64, 64..=127] => _ = self.seq.sounding.follow(&[status, 64, 0]),
                _ => {}
            }
        }
        let ends = self.seq.sounding.release(|c| c == channel);
        self.end(ends);
    }

    /// Ends what sounds and would not sound if the song as it is now had
    /// played up to here: a change took its release away.
    fn release_orphans(&mut self) {
        let mut due = Keys::default();
        let session = &self.state.session;
        if session.playback == Playback::Playing {
            for event in session.song.events().iter().take(self.seq.next) {
                due.follow(&[event.status, event.a, event.b]);
            }
        }
        let ends = self.seq.sounding.release_without(&due);
        self.end(ends);
    }

    fn end(&mut self, ends: Vec<[u8; 3]>) {
        self.seq.out.extend(ends.into_iter().map(|[status, a, b]| Played {
            channel: status & 15,
            message: vec![status, a, b],
            synth_only: is_synth_only(status, a),
            from_keyboard: false,
            ends_nothing: false,
        }));
    }

    fn release_keys(&mut self) {
        self.release_sounding();
        self.close_take();
    }

    // ---- capture ----

    /// Says whether a keyboard is open on a port of its own. Without one,
    /// notes are taken from the recorder's port, as on the Atari.
    pub fn keyboard_apart(&mut self, apart: bool) {
        self.seq.apart = apart;
    }

    pub(super) const fn keyboard_is_apart(&self) -> bool {
        self.seq.apart
    }

    /// Bytes from a keyboard on a port of its own.
    pub fn keyboard(&mut self, bytes: &[u8], now: Duration) {
        self.now = now;
        // What is played belongs to the tick that sounds now.
        self.run_song();
        for byte in bytes {
            let Some(Incoming::Channel { status, a, b }) = self.seq.keyboard.feed(*byte) else { continue };
            let message = Event { tick: 0, status, a, b }.message();
            self.seq.held.follow(&message);
            self.seq.out.push(Played {
                channel: status & 15,
                message,
                synth_only: true,
                from_keyboard: true,
                ends_nothing: false,
            });
            // Its volume pedal is not the recorder's fader.
            if !(self.state.session.moves && moves_mixer(status, a)) {
                self.capture(status, a, b);
            }
        }
    }

    /// The keyboard's port went away, or another one was chosen. What it
    /// held down is released: its own releases will not come any more.
    pub fn keyboard_gone(&mut self, now: Duration) {
        self.now = now;
        self.run_song();
        self.seq.keyboard = Parser::default();
        for [status, a, b] in self.seq.held.release(|_| true) {
            let message = vec![status, a, b];
            self.seq.out.push(Played {
                channel: status & 15,
                message,
                synth_only: true,
                // Made here and not played there: a port that has become the
                // keyboard since gets it too.
                from_keyboard: false,
                ends_nothing: false,
            });
            if !(self.state.session.moves && moves_mixer(status, a)) {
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
        match event.key() {
            Some((key, 0)) => return self.release_held(event, key),
            Some(_)
                if session.position + 1 < session.song.end()
                    && self.seq.ahead.iter().any(|e| e.channel() == channel && e.a == a) =>
            {
                // Struck again in the tick of a short stroke: after its end.
                event.tick += 1;
            }
            _ => {}
        }
        if status & 0xF0 == 0xB0 {
            // Of two values at one time the last one counts. Captured as it
            // stands, nothing is to undo or to save.
            if session.song.last_value(event).is_some_and(|at| session.song.events()[at].b == b) {
                return;
            }
        }
        // A strike comes with its release.
        if session.song.events().len() + 2 > MAX_EVENTS {
            self.close_take();
            self.state.session.capture = false;
            self.state.session.notice = "The song is full, so capture is off.".into();
            return;
        }
        let owed = event.key().map(|(key, _)| release(channel, key, event.tick));
        self.take(|song| {
            if status & 0xF0 == 0xB0 {
                song.replace_control(event);
            } else {
                song.insert(event);
            }
            if let Some(release) = owed {
                song.insert(release);
            }
        });
        if let Some(release) = owed {
            let held = Held { struck: event.tick, until: event.tick };
            self.seq.keys.entry((channel, a)).or_default().push(held);
            if event.tick > self.state.session.position {
                self.seq.ahead.push(release);
            }
        }
        if event.tick > self.state.session.position {
            self.seq.ahead.push(event);
        }
    }

    /// A captured key was let go: its release goes from the place that played
    /// to the place that plays now. The first stroke still down is ended.
    fn release_held(&mut self, event: Event, key: u8) {
        let channel = event.channel();
        let Some(strokes) = self.seq.keys.get_mut(&(channel, key)) else {
            // A key that was already down when the take began has no start here.
            return;
        };
        let Held { struck, until } = strokes.remove(0);
        if strokes.is_empty() {
            self.seq.keys.remove(&(channel, key));
        }
        let (position, end) = (self.state.session.position, self.state.session.song.end());
        let tick = match struck {
            // A short stroke must not end at the moment it begins, where the
            // song has room behind it.
            struck if struck >= position && struck + 1 < end => struck + 1,
            struck => struck.max(position),
        };
        let (old, new) = (release(channel, key, until), Event { tick, ..event });
        if let Some(index) = self.seq.ahead.iter().position(|e| *e == old) {
            self.seq.ahead.remove(index);
        }
        // Of the releases of strokes that are still down, the first one there
        // is that of the first stroke. As it came, the release may look
        // different from the others.
        self.move_releases(|song| _ = song.replace_first(old, new));
        if tick > position {
            self.seq.ahead.push(new);
        }
    }

    /// Moves releases in the song as part of the take, unless that leaves
    /// it as it is: nothing to undo then.
    fn move_releases(&mut self, moves: impl FnOnce(&mut Song)) {
        let mut song = (*self.state.session.song).clone();
        moves(&mut song);
        if song != *self.state.session.song {
            self.take(|now| *now = song);
        }
    }

    /// Keeps the releases of the captured keys that are still down at the
    /// place that plays, behind what was played there.
    fn hold_on(&mut self) {
        let position = self.state.session.position;
        let mut moves = Vec::new();
        for (&(channel, key), strokes) in &mut self.seq.keys {
            for held in strokes.iter_mut().filter(|held| held.until < position) {
                moves.push((release(channel, key, held.until), release(channel, key, position)));
                held.until = position;
            }
        }
        if !moves.is_empty() {
            self.take(|song| moves.into_iter().for_each(|(old, new)| _ = song.move_event(old, new)));
        }
    }

    /// Forgets the captured keys whose note a change took out of the song:
    /// their releases end nothing there any more.
    fn forget_lost_keys(&mut self) {
        let song = &self.state.session.song;
        let at = |tick: u32| &song.events()[song.lower(tick)..song.lower(tick + 1)];
        self.seq.keys.retain(|&(channel, key), strokes| {
            strokes.retain(|held| {
                let strikes =
                    |e: &Event| e.channel() == channel && matches!(e.key(), Some((k, 1..)) if k == key);
                at(held.struck).iter().any(strikes)
                    && at(held.until).contains(&release(channel, key, held.until))
            });
            !strokes.is_empty()
        });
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
        self.end_held_notes();
        if self.seq.last_kind == Some(Kind::Take) {
            // A take that left the song as it was is nothing to undo or to save.
            if self.seq.undo.last() == Some(&self.state.session.song) {
                self.seq.undo.pop();
            }
            let session = &mut self.state.session;
            session.unsaved = !self.seq.is_saved(session);
            session.can_undo = !self.seq.undo.is_empty();
            // The next take is undone by itself.
            self.seq.last_kind = None;
        }
    }

    /// Leaves the captured keys that are still down with their release at
    /// the place that plays, behind what was captured there, as the Atari
    /// does, and not before their strike. The releases that the keyboard
    /// sends later find no note to end.
    fn end_held_notes(&mut self) {
        let position = self.state.session.position;
        let mut moves = Vec::new();
        for ((channel, key), strokes) in mem::take(&mut self.seq.keys) {
            for Held { struck, until } in strokes {
                moves.push((release(channel, key, until), release(channel, key, struck.max(position))));
            }
        }
        self.move_releases(|song| moves.into_iter().for_each(|(old, new)| _ = song.move_event(old, new)));
    }

    /// For a fresh engine after the recorder was lost: the song stays.
    pub(super) fn keep_song(&mut self, fresh: &mut Self) {
        fresh.state.session = mem::take(&mut self.state.session);
        fresh.state.ports = mem::take(&mut self.state.ports);
        fresh.seq = mem::take(&mut self.seq);
    }
}
