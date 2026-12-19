pub(crate) mod audio;
mod effects;
pub(crate) mod sequencer;
mod session;
pub(crate) mod surface;

use crate::{Command, Link, Motion, Playback, Ports, Record, Refusal, State, StripState, Value};
use audio::{AudioBook, EDIT_TIMEOUT, WAVE_TIMEOUT};
use effects::{INSERTS, Load, RETURNS, UnitBook, read_unit};
use sequencer::Sequencer;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use surface::Hands;
use vs_proto::{
    Addr, AudioRead, Bus, EQ_MODE, Identity, Incoming, InsertPart, Mmc, Mtc, Param, Parser, Position,
    RemoteReply, Reply, Routes, Row, STRIPS, SendPart, Setup, Strip, TrackStatus, Unit, UnitParam, decode,
    dt1, identity_request, mmc, remote, rq1,
};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
/// Shortest time between two values for the same control.
const CONTROL_GAP: Duration = ms(5);
/// Shortest time between two data messages, as on the Atari. The recorder's
/// manual asks for at least 25 ms.
const WRITE_GAP: Duration = ms(30);
/// Quiet time before a changed value is read back.
const SETTLE: Duration = ms(300);
/// The same for a row of routing switches while all of them are restored.
const ROW_SETTLE: Duration = ms(40);
/// The song is checked after this many rows, and after the last one.
const ROWS_A_SONG: u8 = 4;
const REPLY_TIMEOUT: Duration = ms(1500);
/// Attempts to find a recorder, and attempts at any one question.
const IDENTITY_ATTEMPTS: u8 = 3;
const ATTEMPTS: u8 = 2;
/// Questions in a row that may stay unanswered while the recorder still says
/// who it is.
const FAILURES: u8 = 2;
/// How often to look for a recorder that does not answer.
const PROBE_EVERY: Duration = ms(5000);
/// The same while it fell silent only just now, and how long that lasts.
const PROBE_SOON: Duration = ms(500);
const JUST_SILENT: Duration = ms(15_000);
const PROBE_TIMEOUT: Duration = ms(500);
const POSITION_EVERY: Duration = ms(200);
const POSITION_MOVING: Duration = ms(100);
/// While the recorder plays it answers a position request with "busy". The
/// requests go on, less often, because the first position tells that it stopped.
const POSITION_BUSY: Duration = ms(250);
/// How often a position that the computer counts is brought up to date.
const COUNT_EVERY: Duration = ms(100);
/// The recorder's code for "busy" in an answer to a remote command.
const BUSY: u8 = 1;
/// How often one group of values is read again, to notice changes made on the
/// recorder's own panel. It sends those only if its MIDI settings say so.
const REFRESH_EVERY: Duration = ms(250);
/// The same after a question that was not answered, so that positions get a turn.
const REFRESH_PAUSE: Duration = ms(500);
/// How long a change is remembered, so that older answers are told apart.
const CHANGE_KEPT: Duration = ms(10_000);
/// MTC counts as present this long after its last message.
const MTC_FRESH: Duration = ms(250);
/// Position reports say nothing about motion this soon after a command.
const MOTION_HOLD: Duration = ms(800);
/// Two positions closer than this do not prove that the recorder stands still.
const STILL: Duration = ms(50);
/// Recording has ended when the recorder stands still for this long.
const RECORD_STILL: Duration = ms(1000);
/// The time a record command has to get the transport going.
const RECORD_START: Duration = ms(3000);
/// How long a reading of the tracks is good enough to record on.
const TRACKS_FRESH: Duration = ms(3000);

const METER_SWITCH: Addr = Addr::new(0, 6, 0x55);
const SONG_NAME: Addr = Addr::new(1, 0, 0);
/// The name and, in the last byte, the sample rate.
const SONG: Ask = Ask::Data { addr: SONG_NAME, count: 13 };
const METERS: Ask = Ask::Data { addr: METER_SWITCH, count: 1 };
const STATUS: Ask = read_group(Param::Status);
/// What the desk shows, read again in turn. The song comes often, because all
/// other values belong to it.
const REFRESH: [Ask; 11] = [
    SONG,
    read_group(Param::Level),
    STATUS,
    read_group(Param::Pan),
    SONG,
    read_group(Param::Mute),
    read_group(Param::Solo),
    SONG,
    read_group(Param::Phase),
    read_group(Param::FaderGroup),
    METERS,
];
/// EQ, inserts, sends, V-Tracks, busses and effects, in turn with the desk.
const DETAIL: [Ask; 21] = [
    read_run(Param::EqOn, 4),
    read_run(Param::MidGain, 4),
    read_run(Param::Insert(Unit::Fx1, InsertPart::Mode), 4),
    read_run(Param::Insert(Unit::Fx2, InsertPart::Send), 4),
    read_run(Param::Insert(Unit::Fx3, InsertPart::Return), 4),
    read_run(Param::Send(Bus::Fx(Unit::Fx1), SendPart::Switch), 4),
    read_run(Param::Send(Bus::Fx(Unit::Fx2), SendPart::Level), 4),
    read_run(Param::Send(Bus::Fx(Unit::Fx3), SendPart::Pan), 4),
    read_run(Param::Send(Bus::Aux, SendPart::Switch), 3),
    read_group(Param::Take),
    read_group(Param::Link),
    read_rows(0),
    read_rows(8),
    read_rows(16),
    read_rows(24),
    read_unit(Unit::Fx1),
    read_unit(Unit::Fx2),
    read_unit(Unit::Fx3),
    read_unit(Unit::Fx4),
    RETURNS,
    INSERTS,
];
const SILENT: &str = "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, \
                      check Device ID, and check both MIDI cables.";
const DEAF: &str = "The recorder says it is there but does not answer questions. Leave any menu that is \
                    open on it, and check SysEx Rx and Tx and Device ID on its MIDI menu.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Identity,
    Data {
        addr: Addr,
        count: u16,
    },
    Position,
    Audio(AudioRead),
    /// The edit in the state. It is sent elsewhere, and only once.
    Edit,
}

impl Ask {
    const fn start(self) -> Option<Addr> {
        match self {
            Self::Data { addr, .. } => Some(addr),
            _ => None,
        }
    }
}

/// One parameter of every strip that has it.
const fn read_group(param: Param) -> Ask {
    match Strip::Track(0).address(param) {
        Some(addr) => Ask::Data {
            addr,
            count: if matches!(param, Param::Status | Param::Take) { 16 } else { STRIPS as u16 },
        },
        None => panic!("every parameter exists on tracks"),
    }
}

/// Several settings whose registers follow each other, for all strips. The
/// recorder answers up to 256 bytes in one message; this stays near 40 ms.
const fn read_run(first: Param, groups: u16) -> Ask {
    Ask::Data { addr: first.base(), count: 32 * (groups - 1) + STRIPS as u16 }
}

/// Eight rows of routing switches.
const fn read_rows(first: u8) -> Ask {
    match (Row::nth(first), Row::nth(first + 7)) {
        (Some(row), Some(last)) => Ask::Data { addr: row.addr(), count: 16 * 7 + last.len() },
        _ => panic!("there are no such rows"),
    }
}

const fn read_row(row: Row) -> Ask {
    Ask::Data { addr: row.addr(), count: row.len() }
}

/// A position report. The recorder took it between the two times.
/// The recorder plays and does not tell where. It was at `blocks` at `since`.
#[derive(Clone, Copy)]
struct Run {
    since: Duration,
    blocks: u32,
    counted: Duration,
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    blocks: u32,
    asked: Duration,
    heard: Duration,
}

#[derive(Debug)]
struct Outstanding {
    ask: Ask,
    sent: Duration,
    attempt: u8,
    /// Which bytes of a data read have arrived.
    got: Vec<bool>,
    /// What arrived of a waveform, and the number of its next packet.
    points: Vec<u8>,
    packet: u16,
}

/// A value that can be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Strip(Strip, Param),
    Unit(Unit, UnitParam),
    /// Two registers of an effect unit, from this one on.
    Pair(Unit, u8),
}

impl Slot {
    /// The question that shows whether a change arrived.
    fn check(self) -> Option<Ask> {
        let (addr, count) = match self {
            // Neighbours can be linked as a stereo pair, so read both.
            Self::Strip(Strip::Track(n), param) => (Strip::Track(n & !1).address(param)?, 2),
            Self::Strip(Strip::Input(n), param) => (Strip::Input(n & !1).address(param)?, 2),
            Self::Unit(unit, param) => (param.address(unit), 1),
            // All of it, in case it has another algorithm by now.
            Self::Pair(unit, _) => return Some(read_unit(unit)),
        };
        Some(Ask::Data { addr, count })
    }
}

/// Bookkeeping for one value we may change.
#[derive(Clone, Copy, Debug, Default)]
struct Change {
    /// Waiting to be sent.
    pending: Option<u8>,
    sent: Option<Duration>,
    check_due: bool,
}

/// All routing switches on their way to the recorder.
#[derive(Clone, Copy, Debug)]
struct Restore {
    routes: Routes,
    row: Row,
    step: Step,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Write,
    /// Sent at this time.
    Settle(Duration),
    Check,
    /// Is it still the same song?
    Song,
}

pub struct Engine {
    state: State,
    parser: Parser,
    mtc: Mtc,
    now: Duration,
    urgent: VecDeque<Vec<u8>>,
    /// Values changed not long ago.
    changes: BTreeMap<Slot, Change>,
    units: [UnitBook; 4],
    audio: AudioBook,
    /// The change of a setting, title or mix that is under way.
    step: Option<session::Step>,
    /// A bit for each read of the MIDI settings that is still to be answered.
    setup_reads: u8,
    /// The two bytes of the song count.
    count: [Option<u8>; 2],
    meters: Change,
    restore: Option<Restore>,
    last_write: Option<Duration>,
    asks: VecDeque<Ask>,
    outstanding: Option<Outstanding>,
    next_probe: Duration,
    next_position: Duration,
    next_refresh: Duration,
    /// Which of [`REFRESH`] is read next.
    refresh: usize,
    last_mtc: Option<Duration>,
    mtc_motion: bool,
    commanded: Option<Duration>,
    sample_rate: Option<u32>,
    /// The last position, and the first one at the same place.
    last: Option<Sample>,
    still: Option<Sample>,
    run: Option<Run>,
    /// The transport was seen running since recording was asked for.
    ran: bool,
    /// Questions in a row without an answer.
    failures: u8,
    /// The last question without an answer, and the last one that was repeated
    /// for that.
    failed: Option<Ask>,
    retried: Option<Ask>,
    silent_since: Duration,
    /// Someone wants the tracks checked, and when that was last asked.
    tracks_wanted: bool,
    tracks_at: Option<Duration>,
    song: [u8; 13],
    seq: Sequencer,
    hands: Hands,
}

impl Engine {
    /// `device` is the wire ID: the recorder's displayed ID minus one.
    pub fn new(device: u8) -> Self {
        Self {
            state: State { device, notice: "Looking for the MIDI port.".into(), ..State::default() },
            parser: Parser::default(),
            mtc: Mtc::default(),
            now: Duration::ZERO,
            urgent: VecDeque::new(),
            changes: Default::default(),
            units: Default::default(),
            audio: AudioBook::default(),
            step: None,
            setup_reads: 0,
            count: [None; 2],
            meters: Change::default(),
            restore: None,
            last_write: None,
            asks: VecDeque::new(),
            outstanding: None,
            next_probe: Duration::ZERO,
            next_position: Duration::ZERO,
            next_refresh: Duration::ZERO,
            refresh: 0,
            last_mtc: None,
            mtc_motion: false,
            commanded: None,
            sample_rate: None,
            last: None,
            still: None,
            run: None,
            ran: false,
            failures: 0,
            failed: None,
            retried: None,
            silent_since: Duration::ZERO,
            tracks_wanted: false,
            tracks_at: None,
            song: [b' '; 13],
            seq: Sequencer::default(),
            hands: Hands::default(),
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The ports beside the recorder's, for whoever opens them.
    pub const fn ports(&mut self) -> &mut Ports {
        &mut self.state.ports
    }

    /// The MIDI port opened. Only reads follow until a command arrives.
    pub fn connected(&mut self, now: Duration) {
        self.forget();
        self.now = now;
        self.state.link = Link::Connecting;
        self.state.notice = "Looking for the recorder.".into();
        self.asks.push_back(Ask::Identity);
    }

    /// The port was opened again while the recorder was silent.
    pub fn reopened(&mut self, now: Duration) {
        self.now = now;
        self.outstanding = None;
        self.asks.clear();
        self.next_probe = now;
    }

    /// The MIDI port went away. Nothing queued survives.
    pub fn lost(&mut self, reason: &str) {
        if self.state.link != Link::Lost {
            self.recorder_lost();
            self.forget();
        }
        self.state.notice = reason.into();
    }

    fn forget(&mut self) {
        self.forget_audio();
        self.forget_task();
        let mut fresh = Self::new(self.state.device);
        fresh.state.audio.edit = self.state.audio.edit.take();
        // What became of it has to stay on view too.
        fresh.state.task = self.state.task.take();
        fresh.now = self.now;
        fresh.state.commands = self.state.commands;
        fresh.state.epoch = self.state.epoch + 1;
        fresh.state.device_known = self.state.device_known;
        // Losing the cable does not stop the recorder.
        fresh.state.record = self.record_after_a_gap();
        fresh.ran = self.ran;
        self.keep_song(&mut fresh);
        fresh.state.surface = std::mem::take(&mut self.state.surface);
        fresh.hands = std::mem::take(&mut self.hands);
        fresh.hands.forget();
        *self = fresh;
    }

    /// REC that only waited for PLAY may have been cancelled meanwhile.
    fn record_after_a_gap(&self) -> Record {
        match self.state.record {
            Record::Pressed if !self.ran => Record::Off,
            record => record,
        }
    }

    /// Forgets everything that was read, and every change not sent yet.
    fn forget_values(&mut self) {
        self.state.strips = [StripState::default(); STRIPS];
        self.state.eq_mode = Value::Unknown;
        self.forget_effects();
        self.forget_audio();
        self.forget_task();
        self.state.song = None;
        self.state.meters_on = Value::Unknown;
        self.state.timecode = None;
        self.place_unknown();
        self.state.motion = Motion::Unknown;
        self.state.motion_reported = false;
        self.state.reading = false;
        self.state.epoch += 1;
        self.failed = None;
        self.retried = None;
        self.sample_rate = None;
        self.last = None;
        self.still = None;
        self.tracks_wanted = false;
        self.tracks_at = None;
        self.changes = Default::default();
        self.meters = Change::default();
        self.hands.forget();
        self.restore = None;
        self.state.restoring = None;
        self.asks.clear();
    }

    /// True when [`poll`](Self::poll) has work within the next few milliseconds.
    pub fn busy(&self) -> bool {
        self.outstanding.is_some()
            || !self.asks.is_empty()
            || !self.urgent.is_empty()
            || self.meters.pending.is_some()
            || self.restore.is_some()
            || self.step.is_some()
            || self.audio.is_busy()
            || self.units.iter().any(UnitBook::is_loading)
            || self.changes.values().any(|c| c.pending.is_some())
    }

    // ---- commands ----

    /// Returns the command's number. The state shows it in
    /// [`commands`](State::commands) from now on, so a state with an older
    /// number says nothing about this command.
    pub fn command(&mut self, command: Command, now: Duration) -> Result<u64, Refusal> {
        self.now = now;
        // A change belongs to the tick of the song that sounds now.
        self.run_song();
        self.carry_out(command)?;
        self.state.commands += 1;
        self.check_tracks();
        Ok(self.state.commands)
    }

    fn carry_out(&mut self, command: Command) -> Result<(), Refusal> {
        match command {
            Command::Song(command) => return self.song_command(command),
            Command::Keyboard { port } => {
                if port != self.state.ports.keyboard {
                    self.keyboard_gone(self.now);
                }
                self.state.ports.keyboard = port;
            }
            Command::Synth { channel, port } => {
                let chosen = self.state.ports.synths.get(usize::from(channel)).ok_or(Refusal::OutOfRange)?;
                if *chosen != port {
                    // Whoever plays the channel next has not heard its keys.
                    self.release_channel(channel);
                    self.state.ports.synths[usize::from(channel)] = port;
                }
            }
            Command::Surface { port } => {
                let recorder = &self.state.ports.recorder;
                if port.is_some() && port == *recorder && self.state.link == Link::Online {
                    return Err(Refusal::RecordersPort);
                }
                if port != self.state.ports.surface {
                    // Not that of the one before: the other is not open yet.
                    self.surface_open(false);
                    self.state.ports.surface = port;
                }
            }
            command => return self.recorder_command(command),
        }
        Ok(())
    }

    fn recorder_command(&mut self, command: Command) -> Result<(), Refusal> {
        if self.state.link == Link::Lost {
            return Err(Refusal::NotConnected);
        }
        if command == Command::Identify {
            self.connected(self.now);
            return Ok(());
        }
        let stop = matches!(command, Command::Transport { action: Mmc::Stop, .. });
        if self.state.link != Link::Online && !(stop && self.state.takes_stop()) {
            return Err(Refusal::NotConnected);
        }
        match command {
            Command::Identify
            | Command::Song(_)
            | Command::Keyboard { .. }
            | Command::Surface { .. }
            | Command::Synth { .. } => {
                unreachable!("handled above")
            }
            Command::ReadMixer => self.read_mixer(),
            Command::Set { param: Param::Status, .. } => return Err(Refusal::OutOfRange),
            Command::Set { param: Param::Link, .. } => return Err(Refusal::OnRecorder),
            Command::Set { strip, param, value } => {
                self.set(strip, param, value)?;
                if let Some((channel, cc)) = strip.cc(param) {
                    self.capture_move(0xB0 | channel, cc, value);
                }
            }
            Command::RestoreRoutes { routes } => {
                if !routes.is_valid() {
                    return Err(Refusal::OutOfRange);
                }
                if self.restore.is_some() {
                    return Err(Refusal::Restoring);
                }
                if self.editing() {
                    return Err(Refusal::Editing);
                }
                if self.step.is_some() {
                    return Err(Refusal::Busy);
                }
                if !self.state.at_rest() {
                    return Err(Refusal::NotStopped);
                }
                // These are overwritten anyway.
                self.changes.retain(|at, _| !matches!(at, Slot::Strip(_, Param::Route(_))));
                let row = Row::nth(0).expect("the first of 32");
                self.restore = Some(Restore { routes, row, step: Step::Write });
                self.state.restoring = Some(0);
                self.state.notice = "Restoring the routing.".into();
            }
            Command::Effect { unit, algorithm, field, value } => {
                self.set_field(unit, algorithm, field, value)?;
            }
            Command::SetUnit { unit, param, value } => {
                self.set_unit(unit, param, value)?;
                if let Some((channel, cc)) = param.cc(unit) {
                    self.capture_move(0xB0 | channel, cc, value);
                }
            }
            Command::Algorithm { unit, number, confirmed } => {
                self.load(unit, Load::Algorithm(number), confirmed)?;
            }
            Command::Patch { unit, number, confirmed } => {
                self.load(unit, Load::Patch(number), confirmed)?;
            }
            Command::Audio(read) => self.read_audio(read)?,
            Command::Edit { .. } if self.step.is_some() => return Err(Refusal::Busy),
            Command::Edit { edit, confirmed } => self.edit(edit, confirmed)?,
            Command::ReadSetup => self.read_setup(),
            Command::ReadSong => self.read_song(),
            Command::Sync { generator, confirmed } => self.set_sync(generator, confirmed)?,
            Command::RenameSong { from, title, confirmed } => self.rename_song(&from, &title, confirmed)?,
            Command::RecallMix { mix, confirmed } => self.recall_mix(mix, confirmed)?,
            Command::Track { track, status } => {
                if track >= 16 {
                    return Err(Refusal::OutOfRange);
                }
                self.set(Strip::Track(track), Param::Status, status.to_register())?;
            }
            Command::ReadTracks => {
                self.tracks_wanted = true;
                self.ask(STATUS);
            }
            Command::Record { tracks } => {
                if self.editing() {
                    return Err(Refusal::Editing);
                }
                if tracks == 0 {
                    return Err(Refusal::NothingArmed);
                }
                self.check_tracks();
                if !self.state.tracks_checked || tracks != self.state.armed() {
                    return Err(Refusal::TracksUnchecked);
                }
                self.transport(Mmc::Record);
            }
            Command::Transport { action: Mmc::Recall(8..) | Mmc::Store(8..), .. } => {
                return Err(Refusal::OutOfRange);
            }
            Command::Transport { action: Mmc::Record, .. }
            | Command::Transport { action: Mmc::Store(_), confirmed: false } => {
                return Err(Refusal::NeedsConfirmation);
            }
            Command::Transport { action, .. } => self.transport(action),
            Command::Meters { on } => {
                self.meters.pending = Some(on.into());
                self.state.meters_on = Value::Sent(on.into());
                if !on {
                    self.state.strips.iter_mut().for_each(|s| s.meter = None);
                }
            }
        }
        Ok(())
    }

    fn set(&mut self, strip: Strip, param: Param, value: u8) -> Result<(), Refusal> {
        if strip.index() >= STRIPS || strip.address(param).is_none() || !param.range().contains(&value) {
            return Err(Refusal::OutOfRange);
        }
        if param == Param::Take && !self.state.at_rest() {
            return Err(Refusal::NotStopped);
        }
        if matches!(param, Param::Route(_)) && self.restore.is_some() {
            return Err(Refusal::Restoring);
        }
        if param.is_shared() {
            let leader = self.state.leader(strip).ok_or(Refusal::ValueUnknown)?;
            if leader != strip {
                return Err(Refusal::Linked);
            }
        }
        if param.is_mid_band() && self.state.eq_mode == Value::Reported(0) {
            return Err(Refusal::TwoBands);
        }
        let known = &mut self.state.strips[strip.index()];
        if known[param] == Value::Unknown {
            return Err(Refusal::ValueUnknown);
        }
        known[param] = Value::Sent(value);
        self.hands_off(strip, param);
        let change = self.changes.entry(Slot::Strip(strip, param)).or_default();
        change.pending = Some(value);
        change.check_due = false;
        Ok(())
    }

    /// A track's status is as the recorder reported it, for all tracks, and
    /// recently enough to record.
    fn check_tracks(&mut self) {
        let fresh = self.tracks_at.is_some_and(|at| self.now - at < TRACKS_FRESH);
        self.state.tracks_checked = fresh
            && self.state.link == Link::Online
            && self.state.strips[..16].iter().all(|s| matches!(s[Param::Status], Value::Reported(_)));
    }

    fn transport(&mut self, action: Mmc) {
        if action == Mmc::LocateZero {
            // The recorder may be shuttling, so stop it before locating.
            self.urgent.push_back(mmc(self.state.device, Mmc::Stop));
        }
        self.urgent.push_back(mmc(self.state.device, action));
        let (motion, notice) = match action {
            Mmc::Stop => (Some(Motion::Stopped), "Stop sent."),
            Mmc::Play => (Some(Motion::Playing), "Play sent."),
            Mmc::Forward => (Some(Motion::Shuttling), "Fast forward sent."),
            Mmc::Rewind => (Some(Motion::Shuttling), "Rewind sent."),
            Mmc::Record => (Some(Motion::Playing), "Record sent. Check that REC is lit on the recorder."),
            Mmc::PunchOut => (Some(Motion::Playing), "Punch out sent."),
            Mmc::LocateZero => (Some(Motion::Stopped), "Return to zero sent."),
            Mmc::Recall(_) => (None, "Locator recall sent."),
            Mmc::Store(_) => (None, "Locator store sent."),
        };
        if let Some(motion) = motion {
            self.state.motion = motion;
            self.state.motion_reported = false;
            self.mtc_motion = false;
        }
        match action {
            Mmc::Record => {
                self.state.record = Record::Sent;
                self.ran = false;
            }
            Mmc::PunchOut if self.state.record != Record::Off => self.state.record = Record::OutSent,
            Mmc::Stop | Mmc::Rewind | Mmc::Forward | Mmc::LocateZero if self.state.record != Record::Off => {
                self.state.record = Record::StopSent;
            }
            _ => {}
        }
        match action {
            Mmc::Play | Mmc::Record => self.song_starts(),
            Mmc::Stop | Mmc::Rewind | Mmc::Forward => self.end_song(),
            Mmc::LocateZero => {
                self.end_song();
                self.state.session.position = 0;
            }
            // Where the locator is, only the recorder knows.
            Mmc::Recall(_) => self.place_unknown(),
            Mmc::PunchOut | Mmc::Store(_) => {}
        }
        self.commanded = Some(self.now);
        self.state.notice = notice.into();
    }

    fn read_mixer(&mut self) {
        for read in [METERS, SONG].into_iter().chain(Param::DESK.map(read_group)).chain(DETAIL) {
            self.ask(read);
        }
        self.look_for_units();
        self.state.reading = true;
        self.next_refresh = self.now + REFRESH_EVERY;
    }

    fn ask(&mut self, ask: Ask) {
        if !self.asks.contains(&ask) {
            self.asks.push_back(ask);
        }
    }

    // ---- input ----

    pub fn receive(&mut self, bytes: &[u8], now: Duration) {
        self.now = now;
        self.run_song();
        for byte in bytes {
            if let Some(message) = self.parser.feed(*byte) {
                self.message(message);
            }
        }
        self.turn_on();
    }

    fn message(&mut self, message: Incoming) {
        self.clock(&message);
        match message {
            Incoming::Start | Incoming::Continue => self.moves(Motion::Playing),
            Incoming::Stop => self.pressed(Mmc::Stop),
            Incoming::QuarterFrame(value) => {
                self.last_mtc = Some(self.now);
                if !self.just_commanded() {
                    self.moves(Motion::Playing);
                }
                self.mtc_motion = true;
                if let Some(time) = self.mtc.piece(value) {
                    self.state.timecode = Some(time);
                    self.place_unknown();
                    self.last = None;
                    self.still = None;
                }
            }
            Incoming::Channel { status, a, b } => self.channel(status, a, b),
            Incoming::SysEx(frame) => {
                if let Some(reply) = decode(self.state.device, &frame) {
                    self.reply(reply);
                }
            }
            _ => {}
        }
    }

    /// The recorder showed what its transport does.
    fn moves(&mut self, motion: Motion) {
        // Some settings of the recorder send no Stop, and Play does not
        // always start it. The song that goes with it ends all the same.
        if motion != Motion::Playing && self.state.session.playback != Playback::Stopped {
            self.recorder_stopped();
        }
        self.state.motion = motion;
        self.state.motion_reported = true;
        self.ran |= motion == Motion::Playing;
        // It cannot record while it stands still or winds.
        if self.state.record == Record::StopSent && motion != Motion::Playing {
            self.state.record = Record::Off;
        }
    }

    /// A transport button was pressed on the recorder.
    fn pressed(&mut self, button: Mmc) {
        match button {
            Mmc::Stop => {
                self.recorder_stopped();
                self.moves(Motion::Stopped);
                self.mtc_motion = false;
                self.state.record = Record::Off;
            }
            Mmc::Play => self.moves(Motion::Playing),
            Mmc::Record => {
                self.state.record = Record::Pressed;
                self.ran = self.state.motion == Motion::Playing;
            }
            Mmc::PunchOut => self.state.record = Record::Off,
            // Positions show winding, and for how long it lasts.
            _ => {}
        }
    }

    fn just_commanded(&self) -> bool {
        self.commanded.is_some_and(|at| self.now - at < MOTION_HOLD)
    }

    fn channel(&mut self, status: u8, a: u8, b: u8) {
        // Meters arrive as polyphonic pressure on channel 16: strip, level.
        if status == 0xAF && self.state.meters_on.get() != Some(0) {
            if let Some(strip) = self.state.strips.get_mut(usize::from(a)).filter(|_| b <= 54) {
                strip.meter = Some(b);
            }
            return;
        }
        if status & 0xF0 == 0xB0
            && (Strip::from_cc(status & 15, a).is_some() || sequencer::returns(status & 15, a).is_some())
        {
            self.capture_move(status, a, b);
        } else if !self.keyboard_is_apart() {
            self.capture(status, a, b);
        }
        if status & 0xF0 != 0xB0 {
            return;
        }
        for unit in Unit::ALL {
            if UnitParam::Return.cc(unit) == Some((status & 15, a)) {
                if self.change(Slot::Unit(unit, UnitParam::Return)).pending.is_none() {
                    self.report_unit(unit, UnitParam::Return, b);
                }
                return;
            }
        }
        if let Some((strip, param)) = Strip::from_cc(status & 15, a) {
            let value = match param {
                Param::Status => TrackStatus::from_cc(b).to_register(),
                _ => b,
            };
            // Someone moved the control on the recorder after our last change.
            if self.change(Slot::Strip(strip, param)).pending.is_none() {
                self.report(strip, param, value);
            }
        }
    }

    fn report(&mut self, strip: Strip, param: Param, value: u8) {
        let valid = match param {
            Param::Status => TrackStatus::from_register(value).is_some(),
            _ => param.range().contains(&value),
        };
        // An old value must not pass for a new one that we cannot read.
        let old = self.state.strips[strip.index()][param];
        let value = if valid { Value::Reported(value) } else { old.in_doubt() };
        self.state.strips[strip.index()][param] = value;
        self.hands.hear(strip, param, self.now);
        if let Some(change) = self.changes.get_mut(&Slot::Strip(strip, param)) {
            change.check_due = false;
        }
    }

    fn reply(&mut self, reply: Reply) {
        match reply {
            Reply::Identity(identity) => self.identified(identity),
            Reply::Pressed(button) => self.pressed(button),
            Reply::Timecode(time) => self.state.timecode = Some(time),
            Reply::Remote(data) => self.remote_reply(&data),
            // Not the answer to a probe, but a sign of life.
            Reply::Data { .. } if self.state.link == Link::Silent && self.state.identity.is_none() => {
                self.next_probe = self.now;
            }
            Reply::Data { addr, data } => {
                if let Some((unit, offset)) = Unit::locate(addr) {
                    self.unit_reply(unit, offset, &data);
                } else {
                    for (i, value) in data.iter().enumerate() {
                        self.register(addr.offset(i as u16), *value);
                    }
                }
                self.heard();
                self.answered(addr, data.len());
            }
        }
    }

    /// The recorder answered a question, which takes more than saying who it is.
    fn heard(&mut self) {
        self.failures = 0;
        if matches!(self.state.link, Link::Connecting | Link::Silent)
            && self.state.identity.is_some_and(|i| i.is_vs1680())
        {
            self.state.notice = format!("VS-1680 connected, Device ID {}.", self.state.device + 1);
            self.state.link = Link::Online;
            self.read_mixer();
        }
    }

    fn identified(&mut self, identity: Identity) {
        let expected = self.outstanding.as_ref().is_some_and(|o| o.ask == Ask::Identity);
        if !expected {
            return;
        }
        self.outstanding = None;
        if !identity.is_vs1680() {
            self.silent("Another device answered. This program needs a Roland VS-1680.");
            self.state.identity = Some(identity);
            self.next_probe = self.now + PROBE_EVERY;
            return;
        }
        let same = identity.device == self.state.device;
        self.state.identity = Some(identity);
        self.state.device = identity.device;
        self.state.device_known = true;
        if self.state.link == Link::Online {
            if same {
                // Something else first: an answer to that shows that the
                // recorder listens, even if it refuses this one again.
                if let Some(failed) = self.failed.take() {
                    self.ask(if failed == METERS { STATUS } else { METERS });
                    if self.retried == Some(failed) {
                        self.retried = None;
                    } else {
                        self.retried = Some(failed);
                        self.ask(failed);
                    }
                }
                return;
            }
            self.forget_values();
            self.state.link = Link::Connecting;
        }
        // Go online with the first answer to a question.
        self.asks.push_back(METERS);
    }

    fn remote_reply(&mut self, data: &[u8]) {
        let reply = match RemoteReply::parse(data) {
            Some(RemoteReply::Now(blocks)) => blocks,
            Some(reply) => return self.audio_reply(reply),
            None => return,
        };
        self.expect_tail(audio::Closed::Position);
        let asked = self.outstanding.as_ref().filter(|o| o.ask == Ask::Position).map(|o| o.sent);
        let (Some(sent), blocks) = (asked, reply) else {
            return;
        };
        self.outstanding = None;
        self.heard();
        self.place_seen(sent, blocks);
        let sample = Sample { blocks, asked: sent, heard: self.now };
        self.state.timecode = None;
        self.run = None;
        self.state.position_counted = false;
        self.state.position =
            self.sample_rate.map(|sample_rate| Position { blocks: sample.blocks, sample_rate });
        self.judge_motion(sample);
    }

    fn place_unknown(&mut self) {
        self.run = None;
        self.state.position = None;
        self.state.position_counted = false;
    }

    /// The recorder refused a position request. The real one does that while
    /// it plays, with the code for "busy", and never while it stands or winds
    /// (seen on a VS-1680 on 2026-12-19). So the refusal tells that it plays,
    /// and the computer counts the position on from the last one it gave.
    pub(super) fn no_position(&mut self, code: u8) {
        let Some(sent) = self.outstanding.take().map(|asked| asked.sent) else {
            return;
        };
        self.heard();
        // Positions from before it played say nothing about those after.
        self.last = None;
        self.still = None;
        self.next_position = self.now + POSITION_BUSY;
        // An answer from before the last command took effect says nothing,
        // unless that command was the one to play.
        let asked_to_play = self.state.motion == Motion::Playing;
        let settled = self.commanded.is_none_or(|at| sent >= at + MOTION_HOLD);
        if code != BUSY || !(settled || asked_to_play) {
            return;
        }
        if self.run.is_none() && self.state.timecode.is_none() {
            // It started when it was told to, or else between two requests.
            let told = self.commanded.filter(|_| asked_to_play && !self.state.motion_reported);
            let since = told.unwrap_or(sent);
            self.run = self.state.position.map(|at| Run { since, blocks: at.blocks, counted: since });
        }
        self.moves(Motion::Playing);
        self.count_position(true);
    }

    /// Brings a position that the computer counts up to date.
    fn count_position(&mut self, now: bool) {
        let Some(run) = self.run else {
            return;
        };
        if self.state.motion != Motion::Playing {
            // It was told to stop. The recorder says where it stands.
            self.run = None;
            return;
        }
        if !now && self.now - run.counted < COUNT_EVERY {
            return;
        }
        let sample_rate = self.sample_rate.unwrap_or(44_100);
        let played = (self.now - run.since).as_secs_f64() * f64::from(sample_rate) / 16.0;
        self.run = Some(Run { counted: self.now, ..run });
        self.state.position =
            Some(Position { blocks: run.blocks.saturating_add(played as u32), sample_rate });
        self.state.position_counted = true;
    }

    /// Two positions tell whether the recorder runs, but only within the limits
    /// of when it can have taken them: a reply can be late.
    fn judge_motion(&mut self, next: Sample) {
        let last = self.last.replace(next);
        let still = self.still.filter(|still| still.blocks == next.blocks).unwrap_or(next);
        self.still = Some(still);
        // Reports from before the last command took effect say nothing.
        let settled = |s: Sample| self.commanded.is_none_or(|at| s.asked >= at + MOTION_HOLD);
        let Some(last) = last.filter(|last| settled(*last)) else {
            return;
        };
        if last.blocks == next.blocks {
            if next.asked.saturating_sub(still.heard) >= STILL {
                self.moves(Motion::Stopped);
            }
            let given_up = self.commanded.is_none_or(|at| self.now >= at + RECORD_START);
            let ended = self.ran || (self.state.record != Record::Pressed && given_up);
            let since = self.commanded.map_or(still.heard, |at| still.heard.max(at + MOTION_HOLD));
            if self.state.record != Record::Off && ended && self.now.saturating_sub(since) >= RECORD_STILL {
                self.state.record = Record::Off;
                self.state.notice = if self.ran {
                    "The recorder has stopped.".into()
                } else {
                    "The recorder did not start recording.".into()
                };
            }
            return;
        }
        let seconds = |blocks| Position { blocks, sample_rate: self.sample_rate.unwrap_or(44_100) }.seconds();
        let moved = seconds(next.blocks) - seconds(last.blocks);
        // At least this fast. Slower than normal means it started in between.
        let speed = moved / (next.heard - last.asked).as_secs_f64();
        self.moves(if moved > 0.0 && speed < 1.6 { Motion::Playing } else { Motion::Shuttling });
    }

    /// A complete answer about the song.
    fn song_read(&mut self) {
        let name = String::from_utf8_lossy(&self.song[..12]).trim_end().to_owned();
        let rate = Position::sample_rate(self.song[12]);
        let changed = self.state.song.as_ref().is_some_and(|song| *song != name)
            || self.sample_rate.is_some() && self.sample_rate != rate;
        if changed {
            let restoring = self.restore.map(|restore| restore.row);
            self.forget_values();
            self.state.notice = match restoring {
                None => "Another song is open on the recorder.".into(),
                Some(row) => format!(
                    "Another song was opened on the recorder while the routing was restored, up to {row}. \
                     Check the routing of both."
                ),
            };
            self.read_mixer();
        }
        self.state.song = Some(name);
        self.sample_rate = rate;
    }

    /// The recorder did not answer, so what we had may be old by now.
    fn unanswered(&mut self, addr: Addr, count: u16) {
        for addr in (0..count).map(|i| addr.offset(i)) {
            if let Some((strip, param)) = Strip::locate(addr) {
                let value = self.state.strips[strip.index()][param];
                self.state.strips[strip.index()][param] = value.in_doubt();
            } else if let Some((unit, param)) = UnitParam::locate(addr) {
                let known = &mut self.state.effects[unit as usize][param];
                *known = known.in_doubt();
            }
        }
        if addr == METER_SWITCH {
            self.state.meters_on = self.state.meters_on.in_doubt();
        }
        // Not known any more: a change of the sync generator needs a fresh reading.
        for field in (0..count).filter_map(|i| Setup::locate(addr.offset(i))) {
            self.state.setup[field as usize] = Value::Unknown;
        }
    }

    fn register(&mut self, addr: Addr, value: u8) {
        if let Some(i) = addr.distance(SONG_NAME).filter(|i| *i < 13) {
            let shown = i == 12 || (0x20..0x7F).contains(&value);
            self.song[i as usize] = if shown { value } else { b' ' };
        } else if addr == METER_SWITCH {
            if value <= 1 && self.meters.pending.is_none() {
                self.state.meters_on = Value::Reported(value);
                self.meters.check_due = false;
            }
        } else if addr == EQ_MODE {
            self.state.eq_mode = if value <= 1 { Value::Reported(value) } else { Value::Unknown };
        } else if self.session_register(addr, value, self.outstanding.as_ref().map_or(self.now, |o| o.sent)) {
        } else if let Some((strip, param)) = Strip::locate(addr) {
            if self.is_out_of_date(Slot::Strip(strip, param)) {
                return;
            }
            let before = self.state.strips[strip.index()][param];
            self.report(strip, param, value);
            if let Value::Sent(wanted) = before {
                let same = match param {
                    Param::Status => TrackStatus::from_register(wanted) == TrackStatus::from_register(value),
                    _ => wanted == value,
                };
                if !same {
                    self.state.notice = format!("The recorder did not accept the change to {strip}.");
                }
            }
        } else {
            self.unit_register(addr, value);
        }
    }

    /// Ticks off the bytes of the outstanding read.
    fn answered(&mut self, start: Addr, len: usize) {
        let Some(open) = &mut self.outstanding else {
            return;
        };
        let (ask, asked) = (open.ask, open.sent);
        let Ask::Data { addr, .. } = ask else {
            return;
        };
        for i in 0..len {
            if let Some(slot) =
                start.offset(i as u16).distance(addr).and_then(|d| open.got.get_mut(d as usize))
            {
                *slot = true;
            }
        }
        if !open.got.iter().all(|g| *g) {
            return;
        }
        self.outstanding = None;
        if self.retried == Some(ask) {
            self.retried = None;
        }
        if ask == SONG {
            self.title_read(asked);
            self.song_read();
            self.song_seen(asked);
            if let Some(Restore { routes, step: Step::Song, .. }) = self.restore {
                self.next_row(routes);
            }
        } else if ask == STATUS && self.tracks_wanted {
            self.tracks_wanted = false;
            self.tracks_at = Some(asked);
        }
        if let Some(restore) = self.restore.filter(|r| r.step == Step::Check && ask == read_row(r.row)) {
            self.row_read(restore);
        }
        self.task_answered(ask, asked);
    }

    /// A row of routing switches was read back.
    fn row_read(&mut self, Restore { routes, row, .. }: Restore) {
        let same = row.strips().all(|strip| {
            let wanted = routes.get(row.bus(), strip).into();
            self.state.strip(strip)[Param::Route(row.bus())] == Value::Reported(wanted)
        });
        if !same {
            self.end_restore(row, "the recorder did not accept it");
            return;
        }
        if (row.bus() + 1).is_multiple_of(ROWS_A_SONG) {
            self.asks.push_front(SONG);
            self.restore = Some(Restore { routes, row, step: Step::Song });
            return;
        }
        self.next_row(routes);
    }

    fn next_row(&mut self, routes: Routes) {
        let done = self.state.restoring.unwrap_or(0) + 1;
        if let Some(row) = Row::nth(done) {
            self.restore = Some(Restore { routes, row, step: Step::Write });
            self.state.restoring = Some(done);
        } else {
            self.restore = None;
            self.state.restoring = None;
            self.state.notice = "The routing is restored. The recorder confirmed every switch.".into();
        }
    }

    fn end_restore(&mut self, row: Row, why: &str) {
        self.restore = None;
        self.state.restoring = None;
        self.state.notice = format!("The routing is only partly restored, up to {row}: {why}.");
    }

    fn restore_routes(&mut self, out: &mut Vec<Vec<u8>>) {
        let Some(mut restore) = self.restore else {
            return;
        };
        let row = restore.row;
        let runs = matches!(self.state.motion, Motion::Playing | Motion::Shuttling);
        if runs || self.state.record.is_on() {
            self.end_restore(row, "the recorder was started");
            return;
        }
        match restore.step {
            // An answer still on its way would report the switches from before.
            Step::Write if self.outstanding.is_none() && self.may_write() => {
                let bytes = restore.routes.row(row);
                out.push(dt1(self.state.device, row.addr(), &bytes));
                self.last_write = Some(self.now);
                for (strip, value) in row.strips().zip(bytes) {
                    self.state.strips[strip.index()][Param::Route(row.bus())] = Value::Sent(value);
                }
                restore.step = Step::Settle(self.now);
            }
            Step::Settle(sent) if self.now - sent >= ROW_SETTLE => {
                self.asks.push_front(read_row(row));
                restore.step = Step::Check;
            }
            _ => return,
        }
        self.restore = Some(restore);
    }

    // ---- output ----

    /// Messages to send now, in order.
    pub fn poll(&mut self, now: Duration) -> Vec<Vec<u8>> {
        self.now = now;
        self.run_song();
        if self.state.link == Link::Lost {
            return Vec::new();
        }
        let mut out: Vec<_> = self.urgent.drain(..).collect();
        self.recording(self.writing());
        self.send_changes(&mut out);
        self.send_loads(&mut out);
        self.send_edit(&mut out);
        self.restore_routes(&mut out);
        self.run_task(&mut out);
        self.schedule();
        self.send_ask(&mut out);
        self.check_tracks();
        out
    }

    /// A reply to a question older than our last change says nothing.
    fn is_out_of_date(&self, slot: Slot) -> bool {
        let change = self.change(slot);
        let asked = self.outstanding.as_ref().map_or(self.now, |o| o.sent);
        change.pending.is_some() || change.sent.is_some_and(|at| at >= asked)
    }

    fn change(&self, slot: Slot) -> Change {
        self.changes.get(&slot).copied().unwrap_or_default()
    }

    fn may_write(&self) -> bool {
        self.last_write.is_none_or(|at| self.now - at >= WRITE_GAP)
    }

    fn send_changes(&mut self, out: &mut Vec<Vec<u8>>) {
        let device = self.state.device;
        if let Some(value) = self.meters.pending.filter(|_| self.may_write()) {
            out.push(dt1(device, METER_SWITCH, &[value]));
            self.last_write = Some(self.now);
            self.meters = Change { pending: None, sent: Some(self.now), check_due: true };
        }
        let waiting: Vec<_> = self.changes.iter().filter_map(|(at, c)| Some((*at, *c, c.pending?))).collect();
        for (at, change, value) in waiting {
            match at {
                // Play was pressed since this was asked for.
                Slot::Strip(strip, Param::Take) if !self.state.at_rest() => {
                    self.changes.remove(&at);
                    self.state.strips[strip.index()][Param::Take] = Value::Unknown;
                    self.ask(read_group(Param::Take));
                    self.state.notice =
                        format!("The recorder does not stand still. {strip} keeps its V-Track.");
                    continue;
                }
                Slot::Pair(unit, _) if !self.may_send_fields(unit) => continue,
                _ => {}
            }
            let cc = match at {
                Slot::Strip(strip, param) => strip.cc(param),
                Slot::Unit(unit, param) => param.cc(unit),
                Slot::Pair(..) => None,
            };
            if let Some((channel, cc)) = cc {
                if change.sent.is_some_and(|sent| self.now - sent < CONTROL_GAP) {
                    continue;
                }
                let value = match at {
                    Slot::Strip(_, Param::Status) => {
                        TrackStatus::from_register(value).map_or(32, TrackStatus::to_cc)
                    }
                    _ => value,
                };
                out.push(vec![0xB0 | channel, cc, value]);
            } else if self.may_write() {
                out.extend(match at {
                    Slot::Strip(strip, param) => strip.address(param).map(|addr| dt1(device, addr, &[value])),
                    Slot::Unit(unit, param) => Some(dt1(device, param.address(unit), &[value])),
                    Slot::Pair(unit, offset) => self.pair_message(unit, offset),
                });
                self.last_write = Some(self.now);
                if let Slot::Pair(unit, offset) = at {
                    self.fields_sent(unit, offset);
                }
            } else {
                continue;
            }
            self.changes.insert(at, Change { pending: None, sent: Some(self.now), check_due: true });
        }
    }

    /// Queues read-backs, position requests and probes that have come due.
    fn schedule(&mut self) {
        let due = |c: &Change, now: Duration| {
            c.check_due && c.pending.is_none() && c.sent.is_some_and(|at| now - at >= SETTLE)
        };
        if self.state.link == Link::Online {
            let mut checks = Vec::new();
            for (at, change) in &mut self.changes {
                if due(change, self.now) {
                    change.check_due = false;
                    checks.extend(at.check());
                }
            }
            // Someone waits for these. They go before the other reads.
            for check in checks.into_iter().rev() {
                self.asks.retain(|ask| *ask != check);
                self.asks.push_front(check);
            }
            // Settled long before that.
            let old = |c: &Change| c.sent.is_some_and(|at| self.now - at > CHANGE_KEPT);
            self.changes.retain(|_, c| c.pending.is_some() || c.check_due || !old(c));
            if due(&self.meters, self.now) {
                self.meters.check_due = false;
                self.ask(Ask::Data { addr: METER_SWITCH, count: 1 });
            }
            if !self.writing() {
                self.read_due_units();
            }
            self.read_wanted_units();
        }
        self.count_position(false);
        let mtc = self.last_mtc.is_some_and(|at| self.now - at < MTC_FRESH);
        if !mtc && self.mtc_motion {
            self.mtc_motion = false;
            // It stopped, or the cable was pulled. Positions will tell.
            self.state.motion = Motion::Unknown;
            self.state.motion_reported = false;
        }
        if self.outstanding.is_some() || !self.asks.is_empty() {
            return;
        }
        self.state.reading = false;
        match self.state.link {
            Link::Silent if self.now >= self.next_probe => self.asks.push_back(Ask::Identity),
            // Before the position, which can be due again after every answer.
            // Leave the cable alone while the recorder writes audio.
            Link::Online if self.now >= self.next_refresh && !self.writing() && self.restore.is_none() => {
                let turn = self.refresh / 2;
                let ask = match self.refresh % 2 {
                    0 => REFRESH[turn % REFRESH.len()],
                    _ => DETAIL[turn % DETAIL.len()],
                };
                if self.worth_asking(ask) {
                    self.asks.push_back(ask);
                }
                self.refresh = (self.refresh + 1) % (2 * REFRESH.len() * DETAIL.len());
                self.next_refresh = self.now + REFRESH_EVERY;
            }
            // The request is a data message too, so it keeps the same distance.
            Link::Online if !mtc && self.now >= self.next_position && self.may_write() => {
                self.asks.push_back(Ask::Position);
            }
            Link::Online if self.may_write() => self.asks.extend(self.wave_piece()),
            _ => {}
        }
    }

    /// The recorder may be writing audio. With REC pressed it waits for PLAY.
    fn writing(&self) -> bool {
        let still = self.state.motion == Motion::Stopped && self.state.motion_reported;
        self.state.record.is_on() && !(self.state.record == Record::Pressed && still)
    }

    fn silent(&mut self, why: &str) {
        if self.state.link != Link::Silent {
            self.forget_values();
            self.state.record = self.record_after_a_gap();
            self.state.link = Link::Silent;
            self.silent_since = self.now;
            self.recorder_silent();
        }
        self.asks.clear();
        self.failures = 0;
        self.state.identity = None;
        self.state.notice = why.into();
        let soon = self.now - self.silent_since < JUST_SILENT;
        self.next_probe = self.now + if soon { PROBE_SOON } else { PROBE_EVERY };
    }

    fn send_ask(&mut self, out: &mut Vec<Vec<u8>>) {
        let patience = match (&self.outstanding, self.state.link) {
            (Some(Outstanding { ask: Ask::Identity, .. }), Link::Silent) => PROBE_TIMEOUT,
            (Some(Outstanding { ask: Ask::Edit, .. }), _) => EDIT_TIMEOUT,
            (Some(Outstanding { ask: Ask::Audio(AudioRead::Wave { .. }), .. }), _) => WAVE_TIMEOUT,
            _ => REPLY_TIMEOUT,
        };
        let attempt = match &self.outstanding {
            Some(open) if self.now - open.sent < patience => return,
            Some(open) => {
                let (ask, attempt) = (open.ask, open.attempt);
                if matches!(ask, Ask::Position | Ask::Audio(_)) && !self.may_write() {
                    return;
                }
                self.outstanding = None;
                let unit = ask.start().and_then(Unit::locate).is_some();
                let limit = match (ask, self.state.link) {
                    _ if unit => 1,
                    // Never twice, and a waveform not by itself.
                    (Ask::Edit | Ask::Audio(AudioRead::Wave { .. }), _) => 1,
                    (Ask::Identity, Link::Connecting) => IDENTITY_ATTEMPTS,
                    (Ask::Identity, Link::Silent) => 1,
                    _ => ATTEMPTS,
                };
                if attempt < limit {
                    self.asks.push_front(ask);
                    attempt + 1
                } else if ask == Ask::Identity {
                    self.silent(SILENT);
                    return;
                } else if self.unit_unanswered(ask) {
                    // Is it only the unit? This one the recorder always answers.
                    self.asks.push_front(METERS);
                    1
                } else {
                    self.failures += 1;
                    self.audio_unanswered(ask);
                    self.task_unanswered(ask);
                    if self.state.link != Link::Online || self.failures >= FAILURES {
                        self.silent(DEAF);
                        return;
                    }
                    if let Ask::Data { addr, count } = ask {
                        self.unanswered(addr, count);
                        if let Some(restore) = self.restore.filter(|r| ask == read_row(r.row) || ask == SONG)
                        {
                            self.end_restore(restore.row, "the recorder did not answer");
                        }
                        self.failed = Some(ask);
                        // Let positions through before the next refresh.
                        self.next_refresh = self.now + REFRESH_PAUSE;
                    }
                    // One unanswered question does not mean the recorder is gone.
                    self.asks.push_front(Ask::Identity);
                    1
                }
            }
            None => 1,
        };
        if self.holds_questions() {
            return;
        }
        // Audio questions are data messages too.
        if matches!(self.asks.front(), Some(Ask::Audio(_))) && !self.may_write() {
            return;
        }
        let Some(ask) = self.asks.pop_front() else {
            return;
        };
        let device = self.state.device;
        let (message, count) = match ask {
            Ask::Identity => (identity_request(None), 0),
            Ask::Data { addr, count } => (rq1(device, addr, count), usize::from(count)),
            Ask::Position => (remote(device, &[4]), 0),
            Ask::Audio(read) => match read.message() {
                Some(message) => (remote(device, &message), 0),
                None => return,
            },
            Ask::Edit => return,
        };
        if ask == Ask::Position {
            let moving = !matches!(self.state.motion, Motion::Stopped | Motion::Unknown);
            self.next_position = self.now + if moving { POSITION_MOVING } else { POSITION_EVERY };
        }
        if matches!(ask, Ask::Position | Ask::Audio(_)) {
            self.last_write = Some(self.now);
        }
        out.push(message);
        self.wait_for(ask, attempt, count);
    }

    fn wait_for(&mut self, ask: Ask, attempt: u8, count: usize) {
        let got = vec![false; count];
        self.outstanding =
            Some(Outstanding { ask, sent: self.now, attempt, got, points: Vec::new(), packet: 0 });
    }
}
