//! The song of the sequencer, and its MIDI files.

use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeStruct};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt, mem,
};

/// A quarter note has 24 ticks and a bar four quarters, as on the Atari.
pub const TICKS_PER_BEAT: u32 = 24;
pub const TICKS_PER_BAR: u32 = 4 * TICKS_PER_BEAT;
pub const MAX_BARS: u16 = 999;
pub const MAX_EVENTS: usize = 100_000;
pub const TEMPI: std::ops::RangeInclusive<u16> = 30..=250;
/// What the Atari can open.
const ATARI_BARS: u16 = 128;
const ATARI_EVENTS: usize = 4096;

/// A channel message at its time. `b` is 0 for the two-byte kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(u32, u8, u8, u8)", into = "(u32, u8, u8, u8)")]
pub struct Event {
    pub tick: u32,
    pub status: u8,
    pub a: u8,
    pub b: u8,
}

impl From<(u32, u8, u8, u8)> for Event {
    fn from((tick, status, a, b): (u32, u8, u8, u8)) -> Self {
        Self { tick, status, a, b }
    }
}

impl From<Event> for (u32, u8, u8, u8) {
    fn from(e: Event) -> Self {
        (e.tick, e.status, e.a, e.b)
    }
}

impl Event {
    pub const fn channel(&self) -> u8 {
        self.status & 15
    }

    /// The key, and how fast it was struck. 0 when it was released.
    pub const fn key(&self) -> Option<(u8, u8)> {
        match self.status & 0xF0 {
            0x90 => Some((self.a, self.b)),
            0x80 => Some((self.a, 0)),
            _ => None,
        }
    }

    pub fn message(&self) -> Vec<u8> {
        let mut message = vec![self.status, self.a];
        if !is_short(self.status) {
            message.push(self.b);
        }
        message
    }

    const fn is_valid(&self) -> bool {
        self.status >= 0x80 && self.status < 0xF0 && self.a < 128 && self.b < 128
    }
}

/// Program change and channel pressure have one data byte.
const fn is_short(status: u8) -> bool {
    status & 0xE0 == 0xC0
}

/// The events of one time while notes are put in. Each has a place to be
/// sorted by, so that a release can go before a strike without moving the
/// events behind it.
struct Group {
    events: Vec<((usize, bool, usize), Event)>,
    /// The place of the first strike of each channel and key.
    struck: BTreeMap<(u8, u8), usize>,
}

impl Group {
    fn of(old: &[Event]) -> Self {
        let mut group = Self { events: Vec::with_capacity(old.len()), struck: BTreeMap::new() };
        old.iter().for_each(|event| group.push(*event));
        group
    }

    /// Behind everything there.
    fn push(&mut self, event: Event) {
        let place = self.events.len();
        if let Some((key, 1..)) = event.key() {
            self.struck.entry((event.channel(), key)).or_insert(place);
        }
        self.events.push(((place, true, 0), event));
    }

    /// Before the first strike of its key, behind the releases put there
    /// before; behind everything when that key is not struck here.
    fn push_release(&mut self, event: Event) {
        match self.struck.get(&(event.channel(), event.a)) {
            Some(&strike) => self.events.push(((strike, false, self.events.len()), event)),
            None => self.push(event),
        }
    }

    fn into_events(mut self) -> impl Iterator<Item = Event> {
        self.events.sort_unstable_by_key(|(place, _)| *place);
        self.events.into_iter().map(|(_, event)| event)
    }
}

/// A note from its start to its release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Note {
    pub start: u32,
    pub length: u32,
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
}

/// As the note editor names it: "B3 at 2.2.12, 6 ticks, velocity 100".
impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { start, length, key, velocity, .. } = *self;
        write!(f, "{} at {}, {length} ticks, velocity {velocity}", key_name(key), place(start))
    }
}

const KEY_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// C4 is key 60.
pub fn key_name(key: u8) -> String {
    format!("{}{}", KEY_NAMES[usize::from(key % 12)], i16::from(key / 12) - 1)
}

/// The key with this name, from C-1 to G9. A flat is written with a `b`.
pub fn key_named(text: &str) -> Option<u8> {
    let mut letters = text.chars();
    let letter = letters.next()?.to_ascii_uppercase();
    let white = [9, 11, 0, 2, 4, 5, 7]
        [usize::try_from(u32::from(letter).checked_sub(65)?).ok().filter(|i| *i < 7)?];
    let rest = letters.as_str();
    let (shift, octave) = match rest.as_bytes().first()? {
        b'#' => (1, &rest[1..]),
        b'b' => (-1, &rest[1..]),
        _ => (0, rest),
    };
    // Only what `key_name` writes: no sign but the one of octave -1.
    let plain = octave == "-1" || !octave.is_empty() && octave.bytes().all(|b| b.is_ascii_digit());
    let octave: i32 = octave.parse().ok().filter(|_| plain && octave.len() <= 2)?;
    u8::try_from((octave + 1) * 12 + white + shift).ok().filter(|key| *key < 128)
}

/// Bar, beat and tick, counted from 1, 1 and 0.
pub fn place(tick: u32) -> String {
    let within = tick % TICKS_PER_BAR;
    format!("{}.{}.{:02}", tick / TICKS_PER_BAR + 1, within / TICKS_PER_BEAT + 1, within % TICKS_PER_BEAT)
}

/// The tick of a place written as bar, as bar and beat, or as [`place`] writes it.
pub fn tick_at(text: &str) -> Option<u32> {
    let number = |part: &str| part.parse::<u32>().ok().filter(|_| part.bytes().all(|b| b.is_ascii_digit()));
    let mut parts = text.split('.').map(number);
    let bar = parts.next()??.checked_sub(1)?;
    let beat = parts.next().unwrap_or(Some(1))?.checked_sub(1).filter(|beat| *beat < 4)?;
    let tick = parts.next().unwrap_or(Some(0)).filter(|tick| *tick < TICKS_PER_BEAT)?;
    if parts.next().is_some() {
        return None;
    }
    bar.checked_mul(TICKS_PER_BAR)?.checked_add(beat * TICKS_PER_BEAT + tick)
}

/// The events of one bar, with ticks from its start.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    events: Vec<Event>,
    /// Whether its controllers moved the recorder's mixer in the song it is from.
    moves: bool,
}

impl Clip {
    pub const fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub(crate) const fn moves(&self) -> bool {
        self.moves
    }

    /// Without some of its events. True when any went.
    pub(crate) fn drop_events(&mut self, which: impl Fn(&Event) -> bool) -> bool {
        let before = self.events.len();
        self.events.retain(|event| !which(event));
        self.events.len() != before
    }
}

/// Events in the order they are played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Song {
    events: Vec<Event>,
    bars: u16,
    bpm: u16,
}

impl Default for Song {
    fn default() -> Self {
        Self { events: Vec::new(), bars: 4, bpm: 120 }
    }
}

#[derive(Serialize, Deserialize)]
struct SongText {
    bars: u16,
    bpm: u16,
    events: Vec<Event>,
}

impl Serialize for Song {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut song = serializer.serialize_struct("Song", 3)?;
        song.serialize_field("bars", &self.bars)?;
        song.serialize_field("bpm", &self.bpm)?;
        song.serialize_field("events", &self.events)?;
        song.end()
    }
}

impl<'de> Deserialize<'de> for Song {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let SongText { bars, bpm, events } = SongText::deserialize(deserializer)?;
        let end = u32::from(bars) * TICKS_PER_BAR;
        let valid = (1..=MAX_BARS).contains(&bars)
            && TEMPI.contains(&bpm)
            && events.len() <= MAX_EVENTS
            && events.iter().all(|e| e.is_valid() && e.tick < end)
            && events.is_sorted_by_key(|e| e.tick);
        valid.then_some(Self { events, bars, bpm }).ok_or_else(|| serde::de::Error::custom("not a song"))
    }
}

/// Why a file cannot be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SongError {
    NotMidi,
    Damaged,
    Format(u16),
    Timecode,
    Tempo,
    TooLong,
    TooManyEvents,
}

impl fmt::Display for SongError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotMidi => f.write_str("This is not a MIDI file."),
            Self::Damaged => f.write_str("The file is damaged or incomplete."),
            Self::Format(n) => write!(f, "The file has MIDI format {n}. Only formats 0 and 1 can be opened."),
            Self::Timecode => f.write_str("The file counts in timecode frames, not in beats."),
            Self::Tempo => {
                write!(f, "The file's tempo is not between {} and {} BPM.", TEMPI.start(), TEMPI.end())
            }
            Self::TooLong => write!(f, "The file is longer than {MAX_BARS} bars."),
            Self::TooManyEvents => write!(f, "The file has more than {MAX_EVENTS} events."),
        }
    }
}

impl std::error::Error for SongError {}

/// A song from a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub song: Song,
    /// Written by VS Studio on the Atari or here, not by another program.
    pub own: bool,
    /// What the song has differently from the file, one sentence each.
    pub changes: Vec<String>,
}

impl Song {
    pub(crate) fn empty(bars: u16, bpm: u16) -> Option<Self> {
        let mut song = Self::default();
        (song.set_bars(bars) && song.set_bpm(bpm)).then_some(song)
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub const fn bars(&self) -> u16 {
        self.bars
    }

    pub const fn bpm(&self) -> u16 {
        self.bpm
    }

    /// Its length in ticks.
    pub fn end(&self) -> u32 {
        u32::from(self.bars) * TICKS_PER_BAR
    }

    pub(crate) fn set_bpm(&mut self, bpm: u16) -> bool {
        let valid = TEMPI.contains(&bpm);
        if valid {
            self.bpm = bpm;
        }
        valid
    }

    /// False when events would be cut off.
    pub(crate) fn set_bars(&mut self, bars: u16) -> bool {
        let end = u32::from(bars) * TICKS_PER_BAR;
        let valid = (1..=MAX_BARS).contains(&bars) && self.events.last().is_none_or(|e| e.tick < end);
        if valid {
            self.bars = bars;
        }
        valid
    }

    /// Index of the first event at `tick` or later.
    pub(crate) fn lower(&self, tick: u32) -> usize {
        self.events.partition_point(|e| e.tick < tick)
    }

    /// Puts it behind the events of the same time. False when there is no room.
    pub(crate) fn insert(&mut self, event: Event) -> bool {
        let room = self.events.len() < MAX_EVENTS && event.tick < self.end() && event.is_valid();
        if room {
            self.events.insert(self.lower(event.tick + 1), event);
        }
        room
    }

    /// Where the same controller has a value at the event's time, as the
    /// last message of its channel there. Only such a value can be put over:
    /// a message behind it may need it, as a program change needs the bank
    /// before it.
    pub(crate) fn last_value(&self, event: Event) -> Option<usize> {
        let (from, to) = (self.lower(event.tick), self.lower(event.tick + 1));
        let last = from + self.events[from..to].iter().rposition(|e| e.channel() == event.channel())?;
        let e = self.events[last];
        ((e.status, e.a) == (event.status, event.a)).then_some(last)
    }

    /// Puts a controller's value in the place of the one that counts at the
    /// same time, where [`last_value`](Self::last_value) finds one.
    pub(crate) fn replace_control(&mut self, event: Event) {
        match self.last_value(event) {
            Some(at) => self.events[at] = event,
            None => _ = self.insert(event),
        }
    }

    /// Takes an event out and puts another one in its place behind the
    /// events of its time. False, with nothing changed, when the first one is
    /// not there or the other one does not fit.
    pub(crate) fn move_event(&mut self, from: Event, to: Event) -> bool {
        let (first, last) = (self.lower(from.tick), self.lower(from.tick + 1));
        let Some(at) = self.events[first..last].iter().rposition(|e| *e == from) else { return false };
        self.move_from(first + at, to)
    }

    /// Puts an event in the place of the first one that is the same as
    /// `from`: where that one is when both have one time, else behind the
    /// events of its time. False, with nothing changed, as for
    /// [`move_event`](Self::move_event).
    pub(crate) fn replace_first(&mut self, from: Event, to: Event) -> bool {
        let (first, last) = (self.lower(from.tick), self.lower(from.tick + 1));
        let Some(at) = self.events[first..last].iter().position(|e| *e == from) else { return false };
        if to.tick == from.tick && to.is_valid() {
            self.events[first + at] = to;
            return true;
        }
        self.move_from(first + at, to)
    }

    /// Takes the event with this index out and puts another one behind the
    /// events of its time.
    fn move_from(&mut self, at: usize, to: Event) -> bool {
        if to.tick >= self.end() || !to.is_valid() {
            return false;
        }
        let place = self.lower(to.tick + 1);
        // Only the events in between move up or down by one.
        if place > at {
            self.events[at..place].rotate_left(1);
            self.events[place - 1] = to;
        } else {
            self.events[place..=at].rotate_right(1);
            self.events[place] = to;
        }
        true
    }

    /// The notes of a channel that sound between the two ticks, by start.
    pub fn notes(&self, channel: u8, from: u32, to: u32) -> Vec<Note> {
        let mut open: [Vec<Note>; 128] = [const { Vec::new() }; 128];
        let mut notes = Vec::new();
        for event in self.events.iter().filter(|e| e.channel() == channel) {
            let Some((key, velocity)) = event.key() else { continue };
            let sounding = &mut open[usize::from(key)];
            // The same key struck again ends the note before.
            notes.extend(sounding.drain(..).map(|n| Note { length: event.tick - n.start, ..n }));
            if velocity > 0 {
                sounding.push(Note { start: event.tick, length: 0, channel, key, velocity });
            }
        }
        // Never released.
        let end = self.end();
        notes.extend(open.into_iter().flatten().map(|n| Note { length: end - n.start, ..n }));
        notes.retain(|n| n.start < to && (n.start >= from || n.start + n.length > from));
        notes.sort_unstable();
        notes
    }

    /// Takes notes out and puts others in, one after the other. False, with
    /// the song in any state, when one to take out is not there or one to put
    /// in has no room.
    pub(crate) fn edit(&mut self, remove: &[Note], add: &[Note]) -> bool {
        self.take_out(remove) && self.put_in(add)
    }

    fn take_out(&mut self, notes: &[Note]) -> bool {
        if notes.is_empty() {
            return true;
        }
        // Where the next event of the same channel and key is.
        let mut next = vec![usize::MAX; self.events.len()];
        let mut seen = [[usize::MAX; 128]; 16];
        for (index, event) in self.events.iter().enumerate().rev() {
            if let Some((key, _)) = event.key() {
                let later = &mut seen[usize::from(event.channel())][usize::from(key)];
                next[index] = mem::replace(later, index);
            }
        }
        // The strikes at the times where notes begin, by channel and key, in
        // their order: many notes of one time are found without a search.
        let starts: BTreeSet<u32> = notes.iter().map(|note| note.start).collect();
        let mut strikes = BTreeMap::<(u32, u8, u8), VecDeque<usize>>::new();
        for tick in starts {
            for index in self.lower(tick)..self.lower(tick + 1) {
                let event = &self.events[index];
                if let Some((key, 1..)) = event.key() {
                    strikes.entry((tick, event.channel(), key)).or_default().push_back(index);
                }
            }
        }
        let mut gone = vec![false; self.events.len()];
        let velocity = |index: usize| self.events[index].key().map(|(_, velocity)| velocity);
        for note in notes {
            let found = strikes.get_mut(&(note.start, note.channel, note.key)).and_then(VecDeque::pop_front);
            let Some(on) = found else {
                return false;
            };
            gone[on] = true;
            // Its own release, if the same key is not struck again before.
            let mut off = next[on];
            let mut passed = vec![on];
            while off != usize::MAX && gone[off] {
                passed.push(off);
                off = next[off];
            }
            // Those taken out are not looked at again.
            passed.into_iter().for_each(|index| next[index] = off);
            if off != usize::MAX && velocity(off) == Some(0) {
                gone[off] = true;
            }
        }
        let mut index = 0;
        self.events.retain(|_| {
            index += 1;
            !gone[index - 1]
        });
        true
    }

    fn put_in(&mut self, notes: &[Note]) -> bool {
        // The events of every time that gets a new one, old ones first.
        let mut groups = BTreeMap::<u32, Group>::new();
        let old = |tick: u32| Group::of(&self.events[self.lower(tick)..self.lower(tick + 1)]);
        let mut count = self.events.len();
        for note in notes {
            let Note { start, length, channel, key, velocity } = *note;
            let valid = start < self.end() && channel < 16 && key < 128 && (1..128).contains(&velocity);
            if !valid || count + 2 > MAX_EVENTS {
                return false;
            }
            count += 2;
            let on = Event { tick: start, status: 0x90 | channel, a: key, b: velocity };
            groups.entry(start).or_insert_with(|| old(start)).push(on);
            let tick = start.saturating_add(length).min(self.end() - 1);
            let off = Event { tick, status: 0x80 | channel, a: key, b: 0 };
            let group = groups.entry(tick).or_insert_with(|| old(tick));
            // Where the same key is struck again, the release comes first.
            if tick > start {
                group.push_release(off);
            } else {
                group.push(off);
            }
        }
        let mut events = Vec::with_capacity(count);
        let mut old = self.events.as_slice();
        for (tick, group) in groups {
            let (before, rest) = old.split_at(old.partition_point(|e| e.tick < tick));
            events.extend_from_slice(before);
            events.extend(group.into_events());
            old = &rest[rest.partition_point(|e| e.tick == tick)..];
        }
        events.extend_from_slice(old);
        self.events = events;
        true
    }

    /// Keys held at the event with this index, as events that strike them again.
    fn held(&self, index: usize) -> Vec<Event> {
        let mut held = [[0; 128]; 16];
        for event in &self.events[..index] {
            if let Some((key, velocity)) = event.key() {
                held[usize::from(event.channel())][usize::from(key)] = velocity;
            }
        }
        struck(&held, 0x90)
    }

    /// Keys held at the event with this index, as one event that strikes
    /// them again for each strike not released yet: a key struck twice
    /// needs two releases.
    fn strikes_held(&self, index: usize) -> Vec<Event> {
        let mut down = vec![[0; 128]; 16];
        for event in &self.events[..index] {
            if let Some((key, velocity)) = event.key() {
                let strikes: &mut usize = &mut down[usize::from(event.channel())][usize::from(key)];
                *strikes = if velocity > 0 { *strikes + 1 } else { strikes.saturating_sub(1) };
            }
        }
        // Only where the key is down for `held` too, so a song cleared
        // there ends what sounds there and no more.
        let held = self.held(index);
        let strikes = |e: &Event| std::iter::repeat_n(*e, down[usize::from(e.channel())][usize::from(e.a)]);
        held.iter().flat_map(strikes).collect()
    }

    /// The bar's events on all channels. Notes that reach beyond it are
    /// shortened to it.
    /// `moves` says whether the song's controllers move the recorder's mixer.
    pub fn copy_bar(&self, bar: u16, moves: bool) -> Clip {
        let begin = u32::from(bar) * TICKS_PER_BAR;
        let (first, last) = (self.lower(begin), self.lower(begin + TICKS_PER_BAR));
        let mut events = self.held(first);
        events.extend(self.events[first..last].iter().map(|e| Event { tick: e.tick - begin, ..*e }));
        let still = self.held(last).into_iter();
        events.extend(still.map(|e| Event {
            tick: TICKS_PER_BAR - 1,
            status: e.status - 0x10,
            a: e.a,
            b: 0,
        }));
        Clip { events, moves }
    }

    /// Whether a bar has no events and no notes that reach into it.
    pub fn is_bar_empty(&self, bar: u16) -> bool {
        let begin = u32::from(bar) * TICKS_PER_BAR;
        let first = self.lower(begin);
        first == self.lower(begin + TICKS_PER_BAR) && self.held(first).is_empty()
    }

    /// Into an empty bar. False when there is no room.
    pub(crate) fn paste_bar(&mut self, bar: u16, clip: &Clip) -> bool {
        let begin = u32::from(bar) * TICKS_PER_BAR;
        let fits = bar < self.bars
            && self.events.len() + clip.events.len() <= MAX_EVENTS
            && clip.events.iter().all(|e| e.is_valid() && e.tick < TICKS_PER_BAR);
        if fits {
            // Behind what is there at the same time, in their own order.
            self.events.extend(clip.events.iter().map(|e| Event { tick: begin + e.tick, ..*e }));
            self.events.sort_by_key(|e| e.tick);
        }
        fits
    }

    /// Takes everything out of a bar. Notes that reach into it end before it,
    /// and what is left of notes that reach beyond it goes too. False when
    /// the song has no room for their releases.
    pub(crate) fn clear_bar(&mut self, bar: u16) -> bool {
        let begin = u32::from(bar) * TICKS_PER_BAR;
        let (first, last) = (self.lower(begin), self.lower(begin + TICKS_PER_BAR));
        let held = self.strikes_held(first);
        // Releases behind the bar whose notes began before or in it.
        let mut owed = self.strikes_held(last);
        let mut index = 0;
        self.events.retain(|e| {
            index += 1;
            if index <= first {
                return true;
            }
            if index <= last {
                return false;
            }
            let Some((key, velocity)) = e.key() else { return true };
            let same = |o: &Event| o.channel() == e.channel() && o.a == key;
            if velocity > 0 {
                // Struck again: the notes before end here.
                owed.retain(|o| !same(o));
                return true;
            }
            let Some(at) = owed.iter().position(same) else { return true };
            owed.swap_remove(at);
            false
        });
        held.into_iter()
            .all(|note| self.insert(Event { tick: begin - 1, status: note.status - 0x10, a: note.a, b: 0 }))
    }

    /// The same bytes as the Atari writes.
    pub fn to_midi(&self) -> Vec<u8> {
        let mut track = vec![0, 0xFF, 0x51, 3];
        let tempo = 60_000_000 / u32::from(self.bpm);
        track.extend(&tempo.to_be_bytes()[1..]);
        let mut last = 0;
        for event in &self.events {
            put_number(&mut track, event.tick - last);
            last = event.tick;
            track.extend(event.message());
        }
        put_number(&mut track, self.end() - last);
        track.extend([0xFF, 0x2F, 0]);
        let mut file = b"MThd\0\0\0\x06\0\0\0\x01\0\x18MTrk".to_vec();
        file.extend((track.len() as u32).to_be_bytes());
        file.extend(track);
        file
    }

    /// Why the Atari cannot open this song, if so.
    pub fn too_big_for_atari(&self) -> Option<String> {
        if self.bars > ATARI_BARS {
            return Some(format!(
                "The Atari opens songs of up to {ATARI_BARS} bars. This one has {}.",
                self.bars
            ));
        }
        (self.events.len() > ATARI_EVENTS).then(|| {
            format!(
                "The Atari opens songs of up to {ATARI_EVENTS} events. This one has {}.",
                self.events.len()
            )
        })
    }

    pub fn from_midi(file: &[u8]) -> Result<Opened, SongError> {
        let mut reader = Reader(file);
        if reader.take(4) != Ok(b"MThd") {
            return Err(SongError::NotMidi);
        }
        let size = reader.number(4)? as usize;
        let mut header = Reader(reader.take(size)?);
        let (format, tracks, division) = (header.number(2)?, header.number(2)?, header.number(2)?);
        if format > 1 {
            return Err(SongError::Format(format as u16));
        }
        if division & 0x8000 != 0 {
            return Err(SongError::Timecode);
        }
        // A file without a track is not an empty song: the Atari refuses it too.
        if division == 0 || tracks == 0 {
            return Err(SongError::Damaged);
        }
        let mut found = Found::default();
        let mut read = 0;
        while read < tracks {
            let kind = reader.take(4)?;
            let size = reader.number(4)? as usize;
            let body = reader.take(size)?;
            // Other kinds of chunks may stand between the tracks.
            if kind == b"MTrk" {
                found.track(body)?;
                read += 1;
            }
        }
        // Tracks that the header does not count are music all the same.
        let mut more = 0;
        loop {
            let mut ahead = Reader(reader.0);
            let (Ok(kind), Ok(size)) = (ahead.take(4), ahead.number(4)) else { break };
            let Ok(body) = ahead.take(size as usize) else { break };
            reader = ahead;
            if kind == b"MTrk" {
                found.track(body)?;
                more += 1;
            }
        }
        let mut opened = found.song(division)?;
        if more > 0 {
            let s = if tracks == 1 { "" } else { "s" };
            let has = tracks + more;
            opened
                .changes
                .push(format!("The file says it has {tracks} track{s} and has {has}. All were read."));
        }
        opened.own = opened.song.to_midi() == file;
        Ok(opened)
    }
}

/// One event for each key with a velocity, on the first tick.
fn struck(held: &[[u8; 128]; 16], status: u8) -> Vec<Event> {
    let channels = (0..).zip(held);
    let keys = channels.flat_map(|(channel, keys)| (0..).zip(keys).map(move |(key, v)| (channel, key, *v)));
    keys.filter(|(.., velocity)| *velocity > 0)
        .map(|(channel, a, b): (u8, u8, u8)| Event { tick: 0, status: status | channel, a, b })
        .collect()
}

/// Seven bits a byte, highest first.
fn put_number(out: &mut Vec<u8>, number: u32) {
    let digits = (1..5).rev().skip_while(|i| number >> (7 * i) == 0);
    out.extend(digits.map(|i| (number >> (7 * i)) as u8 | 128));
    out.push(number as u8 & 127);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SongError> {
        let (taken, rest) = self.0.split_at_checked(n).ok_or(SongError::Damaged)?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, SongError> {
        Ok(self.take(1)?[0])
    }

    fn number(&mut self, bytes: usize) -> Result<u32, SongError> {
        Ok(self.take(bytes)?.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    }

    fn variable(&mut self) -> Result<u32, SongError> {
        let mut number = 0;
        for _ in 0..4 {
            let byte = self.byte()?;
            number = number << 7 | u32::from(byte & 127);
            if byte < 128 {
                return Ok(number);
            }
        }
        Err(SongError::Damaged)
    }

    fn data(&mut self) -> Result<u8, SongError> {
        self.byte().and_then(|b| if b < 128 { Ok(b) } else { Err(SongError::Damaged) })
    }
}

/// What the tracks of a file hold, with the file's own ticks.
#[derive(Default)]
struct Found {
    events: Vec<(u64, Event)>,
    /// Microseconds for a quarter note.
    tempi: Vec<(u64, u32)>,
    end: u64,
    other_meter: bool,
    left_out: bool,
    /// A track goes on behind its end.
    cut: bool,
}

impl Found {
    fn track(&mut self, body: &[u8]) -> Result<(), SongError> {
        let mut reader = Reader(body);
        let (mut tick, mut running) = (0, 0);
        loop {
            tick += u64::from(reader.variable()?);
            let status = match reader.0.first() {
                Some(byte) if *byte >= 128 => reader.byte()?,
                Some(_) if running != 0 => running,
                _ => return Err(SongError::Damaged),
            };
            match status {
                0xFF => {
                    let kind = reader.byte()?;
                    let size = reader.variable()? as usize;
                    let data = reader.take(size)?;
                    running = 0;
                    match (kind, data) {
                        (0x2F, _) => {
                            self.end = self.end.max(tick);
                            self.cut |= !data.is_empty() || !reader.0.is_empty();
                            return Ok(());
                        }
                        (0x51, [a, b, c]) => self.tempi.push((tick, u32::from_be_bytes([0, *a, *b, *c]))),
                        (0x51, _) => return Err(SongError::Damaged),
                        (0x58, [4, 2, ..]) => {}
                        (0x58, _) => self.other_meter = true,
                        _ => self.left_out = true,
                    }
                }
                0xF0 | 0xF7 => {
                    let size = reader.variable()? as usize;
                    reader.take(size)?;
                    running = 0;
                    self.left_out = true;
                }
                0x80..0xF0 => {
                    running = status;
                    let a = reader.data()?;
                    let b = if is_short(status) { 0 } else { reader.data()? };
                    if self.events.len() == MAX_EVENTS {
                        return Err(SongError::TooManyEvents);
                    }
                    self.events.push((tick, Event { tick: 0, status, a, b }));
                }
                _ => return Err(SongError::Damaged),
            }
        }
    }

    fn song(mut self, division: u32) -> Result<Opened, SongError> {
        let mut changes = Vec::new();
        // Keeps the order of the tracks where times are equal.
        self.events.sort_by_key(|(tick, _)| *tick);
        self.tempi.sort_by_key(|(tick, _)| *tick);
        let bpm = self.tempo(&mut changes)?;
        let (beat, division) = (u64::from(TICKS_PER_BEAT), u64::from(division));
        let round = |tick: u64| (2 * tick * beat + division) / (2 * division);
        let end = self.events.last().map_or(0, |(tick, _)| round(*tick) + 1).max(round(self.end)).max(1);
        // One more for a release that is moved behind its note.
        let bars = end.div_ceil(TICKS_PER_BAR.into());
        if bars > MAX_BARS.into() {
            return Err(SongError::TooLong);
        }
        let last = bars * u64::from(TICKS_PER_BAR) - 1;
        let mut struck = [[None; 128]; 16];
        let mut ended = [[0; 128]; 16];
        let mut moved = 0;
        for (tick, event) in &mut self.events {
            let mut at = round(*tick);
            moved += usize::from(at * division != *tick * beat);
            if let Some((key, velocity)) = event.key() {
                let (channel, key) = (usize::from(event.channel()), usize::from(key));
                let on = &mut struck[channel][key];
                if velocity > 0 {
                    // Not before the end of the stroke before, which may have moved.
                    at = at.max(ended[channel][key]);
                } else {
                    if let Some((from, start)) = *on {
                        // Not before its own strike, which may have moved, and
                        // a short note must not end at the moment it begins.
                        at = at.max(start);
                        if from < *tick && start == at {
                            at = (at + 1).min(last);
                        }
                    }
                    ended[channel][key] = at;
                }
                *on = (velocity > 0).then_some((*tick, at));
            }
            event.tick = at as u32;
        }
        if moved > 0 {
            changes.push(format!(
                "{moved} of {} events moved to the nearest of {TICKS_PER_BEAT} steps in a beat.",
                self.events.len()
            ));
        }
        if self.other_meter {
            changes.push("The bars of the file are of another length. Here every bar has four beats.".into());
        }
        if self.left_out {
            changes.push("Names, texts and SysEx in the file are left out.".into());
        }
        if self.cut {
            changes.push("A track of the file goes on behind its end. That part is left out.".into());
        }
        let mut events: Vec<_> = self.events.into_iter().map(|(_, event)| event).collect();
        events.sort_by_key(|e| e.tick);
        Ok(Opened { song: Song { events, bars: bars as u16, bpm }, own: false, changes })
    }

    fn tempo(&self, changes: &mut Vec<String>) -> Result<u16, SongError> {
        let Some((_, first)) = self.tempi.first().copied() else { return Ok(120) };
        if first == 0 {
            return Err(SongError::Damaged);
        }
        let bpm = u16::try_from((60_000_000 + first / 2) / first).map_err(|_| SongError::Tempo)?;
        if !TEMPI.contains(&bpm) {
            return Err(SongError::Tempo);
        }
        let exact = 6e7 / f64::from(first);
        if self.tempi.iter().any(|(_, tempo)| *tempo != first) {
            changes.push(format!("The file changes its tempo. Here it stays at the first one, {bpm} BPM."));
        } else if (exact - f64::from(bpm)).abs() > 0.005 {
            changes.push(format!("The tempo is {bpm} BPM instead of {exact:.2}."));
        }
        Ok(bpm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(tick: u32, key: u8) -> Event {
        Event { tick, status: 0x90, a: key, b: 100 }
    }

    fn off(tick: u32, key: u8) -> Event {
        Event { tick, status: 0x80, a: key, b: 0 }
    }

    #[test]
    fn an_event_moves_behind_the_events_of_its_new_time() {
        let mut song = Song::default();
        let start = [on(0, 60), off(0, 60), on(2, 62), on(5, 64), off(5, 64), on(9, 65)];
        for event in start {
            assert!(song.insert(event));
        }
        // Later, earlier, and within its own time.
        assert!(song.move_event(off(0, 60), off(5, 60)));
        assert_eq!(song.events(), [on(0, 60), on(2, 62), on(5, 64), off(5, 64), off(5, 60), on(9, 65)]);
        assert!(song.move_event(off(5, 60), off(2, 60)));
        assert_eq!(song.events(), [on(0, 60), on(2, 62), off(2, 60), on(5, 64), off(5, 64), on(9, 65)]);
        assert!(song.move_event(on(5, 64), on(5, 64)));
        assert_eq!(song.events(), [on(0, 60), on(2, 62), off(2, 60), off(5, 64), on(5, 64), on(9, 65)]);
        assert!(song.move_event(on(9, 65), Event { tick: song.end() - 1, ..on(9, 65) }));
        assert_eq!(song.events().last(), Some(&on(song.end() - 1, 65)));
        // Of two that are the same, the last one goes.
        assert!(song.insert(on(2, 62)) && song.move_event(on(2, 62), on(3, 62)));
        let at_two: Vec<_> = song.events().iter().filter(|e| e.tick == 2).copied().collect();
        assert_eq!(at_two, [on(2, 62), off(2, 60)]);
        // Nothing changes for an event that is not there, or for a place the song has not.
        let before = song.clone();
        assert!(!song.move_event(off(1, 60), off(3, 60)));
        assert!(!song.move_event(off(2, 60), off(song.end(), 60)));
        assert!(!song.move_event(off(2, 60), Event { a: 200, ..off(3, 60) }));
        assert_eq!(song, before);
    }

    #[test]
    fn a_cleared_bar_ends_each_of_two_strikes_that_reach_over_it() {
        let mut song = Song::default();
        let again = Event { b: 90, ..on(5, 60) };
        for event in [on(0, 60), again, on(100, 62), off(200, 60), off(201, 60), on(210, 60), off(220, 60)] {
            assert!(song.insert(event));
        }
        assert!(song.clear_bar(1));
        assert_eq!(song.events(), [on(0, 60), again, off(95, 60), off(95, 60), on(210, 60), off(220, 60)]);
    }

    /// A key struck again behind the bar is a new note. Its release is its
    /// own, and not one of the notes that the cleared bar ended.
    #[test]
    fn a_note_struck_behind_a_cleared_bar_keeps_its_release() {
        let mut song = Song::default();
        let again = Event { b: 90, ..on(5, 60) };
        for event in [on(0, 60), again, on(200, 60), off(210, 60), off(211, 60), off(212, 60)] {
            assert!(song.insert(event));
        }
        assert!(song.clear_bar(1));
        let ended = [on(0, 60), again, off(95, 60), off(95, 60)];
        assert_eq!(song.events()[..4], ended);
        assert_eq!(song.events()[4..], [on(200, 60), off(210, 60), off(211, 60), off(212, 60)]);
    }
}
