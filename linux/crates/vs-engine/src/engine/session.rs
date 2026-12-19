//! The recorder's MIDI settings, its song's title and count, and the mix of
//! the 16 tracks: one change at a time, each read back before it counts.

use super::{Ask, Change, Engine, SETTLE, SONG, Slot, read_group};
use crate::{Playback, Refusal, Task, TaskKind, TaskStatus, Value};
use std::time::Duration;
use vs_proto::{
    Mix, Param, SONG_COUNT, SONG_TITLE, Setup, Strip, SyncGen, TITLE_LEN, dt1, song_count, title_bytes,
};

const COUNT: Ask = Ask::Data { addr: SONG_COUNT, count: 2 };
const SYNC: Ask = Ask::Data { addr: Setup::Sync.addr(), count: 1 };

/// How far a change has come.
#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    SyncWrite(u8),
    /// Written at `at`. `asked` once its read-back is on the way.
    Sync {
        wanted: u8,
        at: Duration,
        asked: bool,
    },
    /// The title is read first, in a question asked after `since`: an answer
    /// that was on its way then says what the title was.
    TitleCheck {
        title: [u8; TITLE_LEN],
        since: Duration,
    },
    TitleWrite([u8; TITLE_LEN]),
    Title {
        title: [u8; TITLE_LEN],
        at: Duration,
        asked: bool,
    },
    /// `part` messages of the two are sent.
    MixWrite {
        mix: Mix,
        part: usize,
    },
    /// `read` has a bit for the levels and one for the pans.
    Mix {
        mix: Mix,
        at: Duration,
        asked: bool,
        read: u8,
    },
}

/// The four questions that make up the MIDI settings.
fn setup_read(ask: Ask) -> Option<usize> {
    Setup::READS.iter().position(|(addr, count)| ask == Ask::Data { addr: *addr, count: *count })
}

impl Engine {
    pub(super) fn read_setup(&mut self) {
        self.state.setup = Default::default();
        self.setup_reads = 0;
        for (i, (addr, count)) in Setup::READS.into_iter().enumerate() {
            self.ask(Ask::Data { addr, count });
            self.setup_reads |= 1 << i;
        }
        self.state.notice = "Reading the recorder's MIDI settings.".into();
    }

    pub(super) fn read_song(&mut self) {
        self.state.songs = None;
        self.count = [None; 2];
        self.ask(SONG);
        self.ask(COUNT);
    }

    /// What every change of this kind needs before anything else.
    fn may_begin(&self, confirmed: bool) -> Result<(), Refusal> {
        if !confirmed {
            return Err(Refusal::NeedsConfirmation);
        }
        if self.step.is_some() {
            return Err(Refusal::Busy);
        }
        if self.restore.is_some() {
            return Err(Refusal::Restoring);
        }
        if self.editing() {
            return Err(Refusal::Editing);
        }
        Ok(())
    }

    /// Whether the recorder and the song stand still.
    fn rests(&self) -> Result<(), Refusal> {
        if !self.state.at_rest() {
            return Err(Refusal::NotStopped);
        }
        if self.state.session.playback != Playback::Stopped {
            return Err(Refusal::SongPlays);
        }
        Ok(())
    }

    fn begin(&mut self, kind: TaskKind, step: Step, notice: &str) {
        self.state.task = Some(Task { number: self.state.commands + 1, kind, status: TaskStatus::Running });
        self.step = Some(step);
        self.state.notice = notice.into();
    }

    pub(super) fn set_sync(&mut self, generator: SyncGen, confirmed: bool) -> Result<(), Refusal> {
        self.may_begin(confirmed)?;
        self.rests()?;
        if !matches!(self.state.setup(Setup::Sync), Value::Reported(_)) {
            return Err(Refusal::SetupUnread);
        }
        self.begin(
            TaskKind::Sync(generator),
            Step::SyncWrite(generator as u8),
            "Changing the sync generator.",
        );
        Ok(())
    }

    pub(super) fn rename_song(&mut self, from: &str, title: &str, confirmed: bool) -> Result<(), Refusal> {
        let bytes = title_bytes(title).ok_or(Refusal::OutOfRange)?;
        self.may_begin(confirmed)?;
        self.rests()?;
        if self.state.song.as_deref() != Some(from) {
            return Err(Refusal::OtherSong);
        }
        let step = Step::TitleCheck { title: bytes, since: self.now };
        self.begin(TaskKind::Rename(title.trim_end().into()), step, "Checking the title on the recorder.");
        self.ask_first(SONG);
        Ok(())
    }

    pub(super) fn recall_mix(&mut self, mix: Mix, confirmed: bool) -> Result<(), Refusal> {
        if !mix.is_valid() {
            return Err(Refusal::OutOfRange);
        }
        self.may_begin(confirmed)?;
        if self.state.record.is_on() {
            return Err(Refusal::Recording);
        }
        // A fader or pan on its way would arrive after the mix it belongs under.
        let of_the_mix = |param: Param| matches!(param, Param::Level | Param::Pan);
        self.changes.retain(|slot, change| {
            change.pending.is_none()
                || !matches!(slot, Slot::Strip(Strip::Track(_), param) if of_the_mix(*param))
        });
        self.hands.let_go();
        self.begin(
            TaskKind::Mix,
            Step::MixWrite { mix, part: 0 },
            "Setting the levels and pans of the 16 tracks.",
        );
        Ok(())
    }

    fn end_task(&mut self, status: TaskStatus, notice: &str) {
        self.step = None;
        if let Some(task) = &mut self.state.task {
            task.status = status;
        }
        self.state.notice = notice.into();
    }

    /// The recorder went away or has another song. What was written may have arrived.
    pub(super) fn forget_task(&mut self) {
        let unsent = matches!(
            self.step,
            Some(
                Step::SyncWrite(_)
                    | Step::TitleCheck { .. }
                    | Step::TitleWrite(_)
                    | Step::MixWrite { part: 0, .. }
            )
        );
        if let (Some(_), Some(task)) = (self.step.take(), &mut self.state.task) {
            task.status = if unsent { TaskStatus::NotSent } else { TaskStatus::Unanswered };
        }
        self.setup_reads = 0;
        self.count = [None; 2];
        self.state.setup = Default::default();
        self.state.songs = None;
    }

    /// Sends what is due of the change under way, and asks for its read-back.
    pub(super) fn run_task(&mut self, out: &mut Vec<Vec<u8>>) {
        let device = self.state.device;
        let settled = |at: Duration| self.now - at >= SETTLE;
        match self.step {
            Some(Step::SyncWrite(wanted)) if self.may_write() => {
                if self.rests().is_err() {
                    self.end_task(
                        TaskStatus::NotSent,
                        "The recorder was started. Its sync generator is as it was.",
                    );
                    return;
                }
                out.push(dt1(device, Setup::Sync.addr(), &[wanted]));
                self.last_write = Some(self.now);
                self.state.setup[Setup::Sync as usize] = Value::Sent(wanted);
                self.step = Some(Step::Sync { wanted, at: self.now, asked: false });
            }
            Some(Step::Sync { wanted, at, asked: false }) if settled(at) => {
                self.ask_first(SYNC);
                self.step = Some(Step::Sync { wanted, at, asked: true });
            }
            Some(Step::TitleWrite(title)) if self.may_write() => {
                if self.rests().is_err() {
                    self.end_task(TaskStatus::NotSent, "The recorder was started. Nothing was renamed.");
                    return;
                }
                out.push(dt1(device, SONG_TITLE, &title));
                self.last_write = Some(self.now);
                self.step = Some(Step::Title { title, at: self.now, asked: false });
            }
            Some(Step::Title { title, at, asked: false }) if settled(at) => {
                self.ask_first(SONG);
                self.step = Some(Step::Title { title, at, asked: true });
            }
            Some(Step::MixWrite { mix, part }) if self.may_write() => {
                if self.state.record.is_on() {
                    let (status, notice) = match part {
                        0 => (TaskStatus::NotSent, "The recorder records. The mix is as it was."),
                        _ => (
                            TaskStatus::Different,
                            "The recorder records. Only the levels of the mix were set.",
                        ),
                    };
                    self.end_task(status, notice);
                    return;
                }
                let (param, values) = [(Param::Level, mix.levels), (Param::Pan, mix.pans)][part];
                out.push(dt1(device, [Mix::LEVELS, Mix::PANS][part], &values));
                self.last_write = Some(self.now);
                for (track, value) in (0..).zip(values) {
                    let strip = Strip::Track(track);
                    self.state.strips[strip.index()][param] = Value::Sent(value);
                    // Whatever was on its way to this fader is replaced, and older answers say nothing.
                    let sent = Change { pending: None, sent: Some(self.now), check_due: false };
                    self.changes.insert(Slot::Strip(strip, param), sent);
                }
                self.step = Some(match part {
                    0 => Step::MixWrite { mix, part: 1 },
                    _ => Step::Mix { mix, at: self.now, asked: false, read: 0 },
                });
            }
            Some(Step::Mix { mix, at, asked: false, read }) if settled(at) => {
                self.ask_first(read_group(Param::Pan));
                self.ask_first(read_group(Param::Level));
                self.step = Some(Step::Mix { mix, at, asked: true, read });
            }
            _ => {}
        }
    }

    /// Before every other question, and only once.
    fn ask_first(&mut self, ask: Ask) {
        self.asks.retain(|other| *other != ask);
        self.asks.push_front(ask);
    }

    /// A setting or one byte of the song count arrived. True when it was one.
    pub(super) fn session_register(&mut self, addr: vs_proto::Addr, value: u8, asked: Duration) -> bool {
        if let Some(i) = addr.distance(SONG_COUNT).filter(|i| *i < 2) {
            self.count[i as usize] = Some(value);
            return true;
        }
        let Some(field) = Setup::locate(addr) else {
            return false;
        };
        // An answer from before our change says what was, not what is.
        let old = match self.step {
            Some(Step::SyncWrite(_)) => true,
            Some(Step::Sync { at, .. }) => asked < at,
            _ => false,
        };
        if field != Setup::Sync || !old {
            let known = value <= field.maximum();
            self.state.setup[field as usize] = if known { Value::Reported(value) } else { Value::Unknown };
        }
        true
    }

    /// The title arrived, after a rename. The new one is taken over here, so
    /// that it does not pass for another song.
    pub(super) fn title_read(&mut self, asked: Duration) {
        let Some(Step::Title { title, at, .. }) = self.step else {
            return;
        };
        if self.song[..TITLE_LEN] == title {
            self.state.song = Some(String::from_utf8_lossy(&title).trim_end().to_owned());
            self.end_task(TaskStatus::Confirmed, "The recorder confirmed the new title.");
        } else if asked >= at + SETTLE {
            self.end_task(TaskStatus::Different, "The recorder returned a different title.");
        }
    }

    /// A question was answered in full.
    pub(super) fn task_answered(&mut self, ask: Ask, asked: Duration) {
        if let Some(i) = setup_read(ask).filter(|i| self.setup_reads & 1 << i != 0) {
            self.setup_reads &= !(1 << i);
            if self.setup_reads == 0 {
                let all = self.state.setup.iter().all(|value| matches!(value, Value::Reported(_)));
                self.state.notice = if all {
                    "The recorder reported its MIDI settings.".into()
                } else {
                    "The recorder reported a MIDI setting that this program does not know.".into()
                };
            }
        }
        if ask == COUNT {
            self.state.songs = match self.count {
                [Some(high), Some(low)] => song_count([high, low]),
                _ => None,
            };
        }
        match self.step {
            Some(Step::Sync { wanted, at, .. }) if ask == SYNC && asked >= at => {
                if self.state.setup(Setup::Sync) == Value::Reported(wanted) {
                    self.end_task(TaskStatus::Confirmed, "The recorder confirmed the sync generator.");
                } else {
                    self.end_task(TaskStatus::Different, "The recorder returned a different sync generator.");
                }
            }
            // Another title would have counted as another song, which ends the change.
            Some(Step::TitleCheck { title, since }) if ask == SONG && asked > since => {
                self.step = Some(Step::TitleWrite(title));
            }
            Some(Step::Mix { mix, at, asked: true, read }) if asked >= at => {
                let read = read
                    | u8::from(ask == read_group(Param::Level))
                    | u8::from(ask == read_group(Param::Pan)) << 1;
                if read != 3 {
                    self.step = Some(Step::Mix { mix, at, asked: true, read });
                    return;
                }
                let same = (0..16).all(|track: u8| {
                    let strip = self.state.strip(Strip::Track(track));
                    let i = usize::from(track);
                    strip[Param::Level] == Value::Reported(mix.levels[i])
                        && strip[Param::Pan] == Value::Reported(mix.pans[i])
                });
                if same {
                    self.end_task(TaskStatus::Confirmed, "The recorder confirmed the mix.");
                } else {
                    self.end_task(
                        TaskStatus::Different,
                        "The recorder has other levels or pans than the mix.",
                    );
                }
            }
            _ => {}
        }
    }

    /// A question got no answer, also when it was asked again.
    pub(super) fn task_unanswered(&mut self, ask: Ask) {
        if setup_read(ask).is_some_and(|i| self.setup_reads & 1 << i != 0) {
            self.setup_reads = 0;
            self.state.notice =
                "The recorder did not report all of its MIDI settings. Read them again.".into();
        }
        let level_or_pan = ask == read_group(Param::Level) || ask == read_group(Param::Pan);
        match self.step {
            Some(Step::TitleCheck { .. }) if ask == SONG => {
                self.end_task(TaskStatus::NotSent, "The recorder did not answer. Nothing was renamed.");
            }
            Some(Step::Sync { asked: true, .. }) if ask == SYNC => {
                let notice = "The recorder did not answer. Read its MIDI settings to see the sync generator.";
                self.end_task(TaskStatus::Unanswered, notice);
            }
            Some(Step::Title { asked: true, .. }) if ask == SONG => {
                let notice = "The recorder did not answer. Look at its display for the title.";
                self.end_task(TaskStatus::Unanswered, notice);
            }
            Some(Step::Mix { asked: true, .. }) if level_or_pan => {
                self.end_task(
                    TaskStatus::Unanswered,
                    "The recorder did not answer. Read the mixer to see the mix.",
                );
            }
            _ => {}
        }
    }
}
