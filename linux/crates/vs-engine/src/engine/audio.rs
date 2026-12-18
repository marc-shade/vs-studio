//! Names, waveforms and edits of V-Tracks.

use super::{Ask, Engine, ms};
use crate::{EditState, EditStatus, Motion, Refusal, Wave};
use std::time::Duration;
use vs_proto::{AudioRead, Edit, MAX_BLOCK, MAX_POINTS, RemoteReply, VTrack, remote};

/// The recorder closes an answer with a "complete", which says nothing about
/// an edit. It has this long to come.
const TAIL: Duration = ms(500);
/// The time an edit has to be confirmed. It is sent only once.
pub(super) const EDIT_TIMEOUT: Duration = ms(15_000);
/// The time the recorder has to show that it stands still before an edit.
const REST_TIMEOUT: Duration = ms(3000);
/// The recorder answers nothing else while it computes a waveform, so it gets
/// this many blocks at a time. It computes about 4000 a second.
const PIECE_BLOCKS: u32 = 2048;
/// What fits one packet of the answer.
const PIECE_POINTS: u16 = 32;
pub(super) const WAVE_TIMEOUT: Duration = ms(6000);

/// Most points a waveform can have.
pub const WAVE_POINTS: u16 = 4096;

#[derive(Debug, Default)]
pub(super) struct AudioBook {
    /// When the last answer came whose closing "complete" is still missing.
    tail: Option<Duration>,
    /// When the edit in the state was asked for, until it is sent.
    waiting: Option<Duration>,
}

impl AudioBook {
    pub(super) fn is_busy(&self) -> bool {
        self.waiting.is_some()
    }
}

impl Engine {
    pub(super) fn forget_audio(&mut self) {
        self.close_edit(EditStatus::Unanswered);
        self.audio = AudioBook::default();
        let edit = self.state.audio.edit.take();
        self.state.audio = Default::default();
        // What became of it has to stay on view.
        self.state.audio.edit = edit;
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
        self.audio.waiting = Some(self.now);
        self.state.audio.edit =
            Some(EditState { number: self.state.commands + 1, edit, status: EditStatus::Waiting });
        Ok(())
    }

    fn is_sure_of_rest(&self, since: Duration) -> bool {
        self.state.at_rest() && self.last.is_some_and(|seen| seen.asked >= since)
    }

    /// Whether an edit waits only for the closing of an earlier answer. Another
    /// question would bring another one.
    pub(super) fn holds_questions(&self) -> bool {
        self.audio.waiting.is_some_and(|since| self.is_sure_of_rest(since))
    }

    /// The edit goes out once the recorder has shown, after it was asked for,
    /// that it stands still.
    pub(super) fn send_edit(&mut self, out: &mut Vec<Vec<u8>>) {
        let Some(since) = self.audio.waiting else {
            return;
        };
        let started = matches!(self.state.motion, Motion::Playing | Motion::Shuttling);
        if started || self.state.record.is_on() || self.now - since >= REST_TIMEOUT {
            self.audio.waiting = None;
            self.close_edit(EditStatus::NotSent);
            return;
        }
        let tail = self.audio.tail.is_some_and(|at| self.now - at < TAIL);
        if !self.is_sure_of_rest(since) || tail || self.outstanding.is_some() || !self.may_write() {
            return;
        }
        let Some(open) = &mut self.state.audio.edit else {
            return;
        };
        let Some(message) = open.edit.message() else {
            return;
        };
        open.status = EditStatus::Sent;
        self.audio = AudioBook::default();
        self.last_write = Some(self.now);
        out.push(remote(self.state.device, &message));
        self.wait_for(Ask::Edit, 1, 0);
    }

    /// The next piece of the waveform that someone is looking at.
    pub(super) fn wave_piece(&self) -> Option<Ask> {
        let wave = self.state.audio.wave.as_ref()?;
        let have = wave.points.len() as u16;
        let left = wave.wanted - have;
        if left == 0 || wave.failed || !self.state.at_rest() || self.editing() {
            return None;
        }
        let step = u32::from(wave.step);
        let points = (PIECE_BLOCKS / step).clamp(1, PIECE_POINTS.min(MAX_POINTS).into()) as u16;
        let start = wave.start + u32::from(have) * step;
        Some(Ask::Audio(AudioRead::Wave {
            take: wave.take,
            start,
            step: wave.step,
            points: points.min(left),
        }))
    }

    /// An audio question was not answered.
    pub(super) fn audio_unanswered(&mut self, ask: Ask) {
        match ask {
            Ask::Edit => self.close_edit(EditStatus::Unanswered),
            Ask::Audio(AudioRead::Wave { .. }) => self.wave_failed("The recorder did not send the waveform."),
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
            // Closes the answer before, if that is still open.
            (RemoteReply::Complete, _) if self.audio.tail.take().is_some_and(|at| self.now - at < TAIL) => {}
            (RemoteReply::Complete, Some(Ask::Edit)) => self.edit_done(),
            (RemoteReply::Error(code), Some(Ask::Edit)) => {
                self.answered_audio();
                self.close_edit(EditStatus::Refused(code));
            }
            (RemoteReply::Error(code), Some(Ask::Audio(read))) => {
                self.answered_audio();
                self.audio.tail = None;
                let why = error_text(code);
                if matches!(read, AudioRead::Wave { .. }) {
                    self.wave_failed(why);
                } else {
                    self.state.notice = why.into();
                }
            }
            (RemoteReply::Name { take, name }, Some(Ask::Audio(AudioRead::Name { take: asked })))
                if take == asked =>
            {
                self.answered_audio();
                self.state.audio.names.insert(take, name);
            }
            (RemoteReply::Events { take, count }, Some(Ask::Audio(AudioRead::Events { take: asked })))
                if take == asked =>
            {
                self.answered_audio();
                self.state.audio.events.insert(take, count);
            }
            (
                RemoteReply::Wave { take, packet, points },
                Some(Ask::Audio(read @ AudioRead::Wave { take: asked, .. })),
            ) if take == asked => self.wave_packet(read, packet, &points),
            // Late, but it has its closing too.
            (RemoteReply::Name { .. } | RemoteReply::Events { .. }, _) => self.audio.tail = Some(self.now),
            _ => {}
        }
    }

    /// A position came, or another answer that ends with a "complete".
    pub(super) fn expect_tail(&mut self) {
        self.audio.tail = Some(self.now);
    }

    fn answered_audio(&mut self) {
        self.outstanding = None;
        self.expect_tail();
        self.heard();
    }

    fn wave_packet(&mut self, read: AudioRead, packet: u16, values: &[u8]) {
        let AudioRead::Wave { take, start, step, points } = read else {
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
        self.answered_audio();
        let Some(wave) = &mut self.state.audio.wave else {
            return;
        };
        // Someone may have scrolled on meanwhile.
        let next = wave.start + wave.points.len() as u32 * u32::from(wave.step);
        if (wave.take, wave.step, next) == (take, step, start) {
            let left = usize::from(wave.wanted) - wave.points.len();
            wave.points.extend(values.into_iter().take(left));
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
