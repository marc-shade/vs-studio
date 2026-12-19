//! Names, waveforms and edits of V-Tracks.

use super::{Ask, Engine, SONG, ms};
use crate::{Audio, EditState, EditStatus, Motion, Refusal, Wave};
use std::{collections::VecDeque, time::Duration};
use vs_proto::{AudioRead, Edit, MAX_BLOCK, MAX_POINTS, RemoteReply, VTrack, remote};

/// How long an answer is taken to be open when the recorder has not shown
/// that it closes its answers.
const TAIL: Duration = ms(500);
/// The time an edit has to be confirmed. It is sent only once.
pub(super) const EDIT_TIMEOUT: Duration = ms(15_000);
/// The time the recorder has to show that it stands still before an edit.
const REST_TIMEOUT: Duration = ms(3000);
/// How old the last look at its position may be when the edit leaves.
const REST_FRESH: Duration = ms(300);
/// After this a closing is given up, also from a recorder that closes its
/// answers. Without it one lost closing would hold every later edit.
const CLOSING_LOST: Duration = REST_TIMEOUT;
/// A byte takes this long on a MIDI cable, so no answer to a message is
/// quicker than its length times this.
const BYTE_TIME: Duration = Duration::from_micros(320);
/// The recorder answers nothing else while it computes a waveform, so it gets
/// this many blocks at a time. It computes about 4000 a second.
const PIECE_BLOCKS: u32 = 2048;
/// What fits one packet of the answer.
const PIECE_POINTS: u16 = 32;
pub(super) const WAVE_TIMEOUT: Duration = ms(6000);

/// Most points a waveform can have.
pub const WAVE_POINTS: u16 = 4096;

/// The answers that the recorder may close with a "complete".
#[derive(Clone, Copy, Debug)]
pub(super) enum Closed {
    Position = 1,
    Name = 2,
    Events = 4,
    Wave = 8,
}

#[derive(Debug, Default)]
pub(super) struct AudioBook {
    /// The answers whose closing "complete" is still missing: when each came
    /// and of which kind it was. Such a "complete" says nothing about an edit.
    owed: VecDeque<(Duration, Closed)>,
    /// The kinds that the recorder was seen to close. For those a closing
    /// that is late is still one. Not every recorder closes every kind.
    closes: u8,
    /// When the edit in the state was asked for, until it is sent.
    waiting: Option<Duration>,
    /// What the recorder showed since then: its song, where it stands, and
    /// that it stood there twice.
    song_seen: bool,
    place: Option<u32>,
    stands: bool,
    /// When it last showed its position.
    place_at: Duration,
    /// Before this no answer to the edit can have arrived.
    edit_read: Duration,
    /// Blocks and peak of a point of the waveform that is read in pieces.
    part: Option<(u32, u8)>,
    /// The recorder may be writing audio.
    recording: bool,
}

impl AudioBook {
    pub(super) fn is_busy(&self) -> bool {
        self.waiting.is_some()
    }

    /// The edit was sent or given up.
    fn end_wait(&mut self) {
        (self.waiting, self.song_seen, self.place, self.stands) = (None, false, None, false);
    }
}

impl Engine {
    pub(super) fn forget_audio(&mut self) {
        self.close_edit(EditStatus::Unanswered);
        self.audio.end_wait();
        self.audio.part = None;
        let edit = self.state.audio.edit.take();
        // What became of it has to stay on view.
        let Audio { recordings, moved, .. } = self.state.audio;
        self.state.audio = Audio { edit, recordings, moved, ..Default::default() };
    }

    /// What was read is being recorded over.
    pub(super) fn recording(&mut self, on: bool) {
        if on {
            (self.state.audio.wave, self.state.audio.events) = Default::default();
            self.state.audio.recordings += u64::from(!self.audio.recording);
        }
        self.audio.recording = on;
    }

    /// Gives an edit that is under way its end.
    fn close_edit(&mut self, sent: EditStatus) {
        let Some(open) = &mut self.state.audio.edit else {
            return;
        };
        match open.status {
            EditStatus::Waiting => open.status = EditStatus::NotSent,
            EditStatus::Sent => open.status = sent,
            _ => return,
        }
        self.state.notice = open.to_string();
    }

    pub(super) fn editing(&self) -> bool {
        self.state.audio.edit.as_ref().is_some_and(EditState::is_open)
    }

    pub(super) fn read_audio(&mut self, read: AudioRead) -> Result<(), Refusal> {
        if self.writing() {
            return Err(Refusal::NotStopped);
        }
        if let AudioRead::Wave { take, start, step, points } = read {
            // It would not hear Stop while it computes.
            if !self.state.at_rest() {
                return Err(Refusal::NotStopped);
            }
            let end = u64::from(start) + u64::from(step) * u64::from(points);
            if step == 0 || step >= 1 << 14 || !(1..=WAVE_POINTS).contains(&points) || end > MAX_BLOCK.into()
            {
                return Err(Refusal::OutOfRange);
            }
            self.audio.part = None;
            self.state.audio.wave = Some(Wave {
                number: self.state.commands + 1,
                take,
                start,
                step,
                wanted: points,
                points: Vec::new(),
                failed: false,
            });
        } else {
            // Until the recorder has answered, what was known is not shown as
            // if it were the answer.
            match read {
                AudioRead::Name { take } => _ = self.state.audio.names.remove(&take),
                AudioRead::Events { take } => _ = self.state.audio.events.remove(&take),
                AudioRead::Wave { .. } => {}
            }
            self.ask(Ask::Audio(read));
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, edit: Edit, confirmed: bool) -> Result<(), Refusal> {
        if edit.message().is_none() {
            return Err(Refusal::OutOfRange);
        }
        if self.editing() {
            return Err(Refusal::Editing);
        }
        if self.restore.is_some() {
            return Err(Refusal::Restoring);
        }
        if !self.state.at_rest() {
            return Err(Refusal::NotStopped);
        }
        if !confirmed {
            return Err(Refusal::NeedsConfirmation);
        }
        // Its picture of the audio is about to be wrong.
        self.state.audio.wave = None;
        self.audio.end_wait();
        self.audio.waiting = Some(self.now);
        // Its song and its place, as they are now and not as they were.
        self.asks.retain(|ask| *ask != SONG);
        self.asks.push_front(SONG);
        self.next_position = self.now;
        self.state.audio.edit =
            Some(EditState { number: self.state.commands + 1, edit, status: EditStatus::Waiting });
        Ok(())
    }

    /// Since the edit was asked for the recorder showed the same song, and
    /// twice that it stands at the same place.
    fn is_sure_of_rest(&self) -> bool {
        self.state.at_rest() && self.audio.song_seen && self.audio.stands
    }

    /// Whether an edit waits only for the closing of an earlier answer. Another
    /// question would bring another one.
    pub(super) fn holds_questions(&self) -> bool {
        self.audio.waiting.is_some() && self.is_sure_of_rest()
    }

    /// The recorder answered a question about its song that was asked at `asked`.
    pub(super) fn song_seen(&mut self, asked: Duration) {
        self.audio.song_seen |= self.audio.waiting.is_some_and(|since| asked >= since);
    }

    /// The same for its position.
    pub(super) fn place_seen(&mut self, asked: Duration, blocks: u32) {
        if self.audio.waiting.is_none_or(|since| asked < since) {
            return;
        }
        self.audio.stands = self.audio.place == Some(blocks);
        self.audio.place = Some(blocks);
        self.audio.place_at = self.now;
        if !self.audio.stands {
            self.next_position = self.now;
        }
    }

    /// The edit goes out once the recorder has shown, after it was asked for,
    /// that it stands still.
    pub(super) fn send_edit(&mut self, out: &mut Vec<Vec<u8>>) {
        let Some(since) = self.audio.waiting else {
            return;
        };
        let started = matches!(self.state.motion, Motion::Playing | Motion::Shuttling);
        if started || self.state.record.is_on() || self.now - since >= REST_TIMEOUT {
            self.audio.end_wait();
            self.close_edit(EditStatus::NotSent);
            return;
        }
        if !self.is_sure_of_rest() || self.owes_closing() || self.outstanding.is_some() {
            return;
        }
        // A recorder that closes nothing is given the time of a closing after every answer.
        let closes = self.audio.closes & Closed::Position as u8 != 0;
        let fresh = if closes { REST_FRESH } else { TAIL + REST_FRESH };
        if self.now - self.audio.place_at > fresh {
            // A closing kept it waiting. Where the recorder stood then says
            // nothing now, so it is asked again.
            (self.audio.place, self.audio.stands) = (None, false);
            self.next_position = self.now;
            return;
        }
        if !self.may_write() {
            return;
        }
        let Some(open) = &mut self.state.audio.edit else {
            return;
        };
        let Some(message) = open.edit.message() else {
            return;
        };
        open.status = EditStatus::Sent;
        self.state.audio.moved += u64::from(open.edit.moves_audio());
        self.audio.end_wait();
        self.last_write = Some(self.now);
        let message = remote(self.state.device, &message);
        self.audio.edit_read = self.now + BYTE_TIME * message.len() as u32;
        out.push(message);
        self.wait_for(Ask::Edit, 1, 0);
    }

    /// The next piece of the waveform that someone is looking at.
    pub(super) fn wave_piece(&self) -> Option<Ask> {
        let free = self.state.at_rest() && !self.editing();
        self.wave_next().filter(|_| free).map(Ask::Audio)
    }

    /// What the waveform on view needs next from the recorder. Its answers
    /// say neither where they begin nor which question they belong to. The
    /// recorder answers in order, and after a question that got no answer a
    /// position is due before the next piece, so an answer that comes late
    /// finds no piece waiting.
    fn wave_next(&self) -> Option<AudioRead> {
        let wave = self.state.audio.wave.as_ref()?;
        let have = wave.points.len() as u16;
        let left = wave.wanted - have;
        if left == 0 || wave.failed {
            return None;
        }
        let (take, step) = (wave.take, u32::from(wave.step));
        let start = wave.start + u32::from(have) * step;
        if step > PIECE_BLOCKS {
            // A part of one point.
            let done = self.audio.part.map_or(0, |(blocks, _)| blocks);
            let part = (step - done).min(PIECE_BLOCKS) as u16;
            return Some(AudioRead::Wave { take, start: start + done, step: part, points: 1 });
        }
        let points = (PIECE_BLOCKS / step).clamp(1, PIECE_POINTS.min(MAX_POINTS).into()) as u16;
        Some(AudioRead::Wave { take, start, step: wave.step, points: points.min(left) })
    }

    /// An audio question was not answered.
    pub(super) fn audio_unanswered(&mut self, ask: Ask) {
        match ask {
            Ask::Edit => self.close_edit(EditStatus::Unanswered),
            // Not the waveform that someone asked for meanwhile.
            Ask::Audio(read @ AudioRead::Wave { .. }) if self.wave_next() == Some(read) => {
                self.wave_failed("The recorder did not send the waveform.");
            }
            _ => {}
        }
    }

    fn wave_failed(&mut self, why: &str) {
        if let Some(wave) = &mut self.state.audio.wave {
            wave.failed = true;
            self.state.notice = why.into();
        }
    }

    pub(super) fn audio_reply(&mut self, reply: RemoteReply) {
        let ask = self.outstanding.as_ref().map(|o| o.ask);
        match (reply, ask) {
            // Closes the last answer that is open: the recorder answers in
            // order. One before it that is open too keeps waiting for its own.
            (RemoteReply::Complete, _) if self.owes_closing() => {
                self.forget_closings();
                let kinds = self.audio.owed.pop_back().map_or(0, |(_, kind)| kind as u8);
                self.audio.closes |= kinds;
            }
            // The recorder cannot have read the edit yet.
            (RemoteReply::Complete, Some(Ask::Edit)) if self.now < self.audio.edit_read => {}
            (RemoteReply::Complete, Some(Ask::Edit)) => self.edit_done(),
            (RemoteReply::Error(code), Some(Ask::Edit)) => {
                self.answered_audio(None);
                self.close_edit(EditStatus::Refused(code));
            }
            (RemoteReply::Error(code), Some(Ask::Position)) => self.no_position(code),
            (RemoteReply::Error(code), Some(Ask::Audio(read))) => {
                self.answered_audio(None);
                let why = error_text(code);
                if !matches!(read, AudioRead::Wave { .. }) {
                    self.state.notice = why.into();
                } else if self.wave_next() == Some(read) {
                    // Not the waveform that someone asked for meanwhile.
                    self.wave_failed(why);
                }
            }
            (RemoteReply::Name { take, name }, Some(Ask::Audio(AudioRead::Name { take: asked })))
                if take == asked =>
            {
                self.answered_audio(Some(Closed::Name));
                self.state.audio.names.insert(take, name);
            }
            (RemoteReply::Events { take, count }, Some(Ask::Audio(AudioRead::Events { take: asked })))
                if take == asked =>
            {
                self.answered_audio(Some(Closed::Events));
                self.state.audio.events.insert(take, count);
            }
            (
                RemoteReply::Wave { take, packet, points },
                Some(Ask::Audio(read @ AudioRead::Wave { take: asked, .. })),
            ) if take == asked => self.wave_packet(read, packet, &points),
            // Late, but it has its closing too.
            (RemoteReply::Name { .. }, _) => self.expect_tail(Closed::Name),
            (RemoteReply::Events { .. }, _) => self.expect_tail(Closed::Events),
            (RemoteReply::Wave { .. }, _) => self.expect_tail(Closed::Wave),
            _ => {}
        }
    }

    /// An answer came that the recorder may end with a "complete".
    pub(super) fn expect_tail(&mut self, kind: Closed) {
        self.forget_closings();
        self.audio.owed.push_back((self.now, kind));
    }

    /// Whether a closing is still to come. A recorder that was never seen to
    /// close an answer of this kind gets a short time for it.
    fn is_owed(&self, (at, kind): (Duration, Closed)) -> bool {
        let limit = if self.audio.closes & kind as u8 != 0 { CLOSING_LOST } else { TAIL };
        self.now - at < limit
    }

    /// Drops the closings that are given up.
    fn forget_closings(&mut self) {
        let owed = std::mem::take(&mut self.audio.owed);
        self.audio.owed = owed.into_iter().filter(|one| self.is_owed(*one)).collect();
    }

    /// Whether the next "complete" closes an answer.
    fn owes_closing(&self) -> bool {
        self.audio.owed.iter().any(|one| self.is_owed(*one))
    }

    /// The question is answered, with something that the recorder may close.
    fn answered_audio(&mut self, closed: Option<Closed>) {
        self.outstanding = None;
        if let Some(kind) = closed {
            self.expect_tail(kind);
        }
        self.heard();
    }

    fn wave_packet(&mut self, read: AudioRead, packet: u16, values: &[u8]) {
        let AudioRead::Wave { step, points, .. } = read else {
            return;
        };
        let Some(open) = &mut self.outstanding else {
            return;
        };
        // Each packet starts where the one before ended.
        let before = open.points.len();
        if packet != open.packet || before + values.len() > usize::from(points) {
            open.packet = u16::MAX;
            return;
        }
        open.packet += 1;
        open.points.extend(values);
        open.sent = self.now;
        if open.points.len() < usize::from(points) {
            return;
        }
        let values = std::mem::take(&mut open.points);
        self.answered_audio(Some(Closed::Wave));
        // Someone may have scrolled on meanwhile.
        if self.wave_next() != Some(read) {
            return;
        }
        let Some(wave) = &mut self.state.audio.wave else {
            return;
        };
        if u32::from(wave.step) <= PIECE_BLOCKS {
            wave.points.extend(values);
            return;
        }
        let (done, peak) = self.audio.part.take().unwrap_or_default();
        let (done, peak) = (done + u32::from(step), peak.max(values[0]));
        if done == u32::from(wave.step) {
            wave.points.push(peak);
        } else {
            self.audio.part = Some((done, peak));
        }
    }

    fn edit_done(&mut self) {
        self.outstanding = None;
        self.heard();
        self.close_edit(EditStatus::Confirmed);
        let Some(edit) = self.state.audio.edit.as_ref().map(|open| open.edit.clone()) else {
            return;
        };
        let audio = &mut self.state.audio;
        let known: Vec<VTrack> = match edit {
            Edit::Rename { take, .. } => vec![take],
            // Any of them can have changed.
            _ => audio.names.keys().chain(audio.events.keys()).copied().collect(),
        };
        let moved = edit.moves_audio();
        if moved {
            audio.events.clear();
        }
        audio.names.retain(|take, _| !known.contains(take));
        for take in known {
            self.ask(Ask::Audio(AudioRead::Name { take }));
            if moved {
                self.ask(Ask::Audio(AudioRead::Events { take }));
            }
        }
    }
}

pub(crate) const fn error_text(code: u8) -> &'static str {
    match code {
        1 => "The recorder is busy.",
        5 => "The song is protected on the recorder.",
        _ => "The recorder declined the request.",
    }
}
