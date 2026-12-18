use crate::{Command, Link, Motion, Refusal, State, Value};
use std::{collections::VecDeque, time::Duration};
use vs_proto::{
    Addr, Identity, Incoming, Mmc, Mtc, Param, Parser, Position, Reply, STRIPS, Strip, TrackStatus, decode,
    dt1, identity_request, mmc, remote, rq1,
};

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
/// Shortest time between two values for the same control.
const CONTROL_GAP: Duration = ms(5);
/// Shortest time between two parameter writes, as on the Atari.
const WRITE_GAP: Duration = ms(30);
/// Quiet time before a changed value is read back.
const SETTLE: Duration = ms(300);
const REPLY_TIMEOUT: Duration = ms(1500);
/// Attempts to find a recorder, and attempts at any one question.
const IDENTITY_ATTEMPTS: u8 = 3;
const ATTEMPTS: u8 = 2;
/// How often to look for a recorder that does not answer.
const PROBE_EVERY: Duration = ms(5000);
const POSITION_EVERY: Duration = ms(200);
const POSITION_MOVING: Duration = ms(100);
/// How often one group of values is read again, to notice changes made on the
/// recorder's own panel. It sends those only if its MIDI settings say so.
const REFRESH_EVERY: Duration = ms(1000);
/// MTC counts as present this long after its last message.
const MTC_FRESH: Duration = ms(250);
/// Position reports say nothing about motion this soon after a command.
const MOTION_HOLD: Duration = ms(800);

const METER_SWITCH: Addr = Addr::new(0, 6, 0x55);
const SONG_NAME: Addr = Addr::new(1, 0, 0);
const SONG_RATE: Addr = Addr::new(1, 0, 0x0C);
const SILENT: &str = "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, \
                      check Device ID, and check both MIDI cables.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Identity,
    Data { addr: Addr, count: u16 },
    Position,
}

#[derive(Debug)]
struct Outstanding {
    ask: Ask,
    sent: Duration,
    attempt: u8,
    /// Which bytes of a data read have arrived.
    got: Vec<bool>,
}

/// Bookkeeping for one value we may change.
#[derive(Clone, Copy, Debug, Default)]
struct Change {
    /// Waiting to be sent.
    pending: Option<u8>,
    sent: Option<Duration>,
    check_due: bool,
}

pub struct Engine {
    state: State,
    parser: Parser,
    mtc: Mtc,
    now: Duration,
    urgent: VecDeque<Vec<u8>>,
    changes: [[Change; Param::ALL.len()]; STRIPS],
    meters: Change,
    last_write: Option<Duration>,
    asks: VecDeque<Ask>,
    outstanding: Option<Outstanding>,
    next_probe: Duration,
    next_position: Duration,
    next_refresh: Duration,
    /// Which of [`Param::ALL`] is read again next.
    refresh: usize,
    last_mtc: Option<Duration>,
    mtc_motion: bool,
    commanded: Option<Duration>,
    sample_rate: Option<u32>,
    /// When the last reported position was asked for.
    position_at: Option<Duration>,
    song: [u8; 12],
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
            meters: Change::default(),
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
            position_at: None,
            song: [b' '; 12],
        }
    }

    pub fn state(&self) -> &State {
        &self.state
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
        self.forget();
        self.state.notice = reason.into();
    }

    fn forget(&mut self) {
        let mut fresh = Self::new(self.state.device);
        fresh.now = self.now;
        *self = fresh;
    }

    /// True when [`poll`](Self::poll) has work within the next few milliseconds.
    pub fn busy(&self) -> bool {
        self.outstanding.is_some()
            || !self.asks.is_empty()
            || !self.urgent.is_empty()
            || self.meters.pending.is_some()
            || self.changes.iter().flatten().any(|c| c.pending.is_some())
    }

    // ---- commands ----

    pub fn command(&mut self, command: Command, now: Duration) -> Result<(), Refusal> {
        self.now = now;
        if self.state.link == Link::Lost {
            return Err(Refusal::NotConnected);
        }
        if command == Command::Identify {
            self.connected(now);
            return Ok(());
        }
        if self.state.link != Link::Online {
            return Err(Refusal::NotConnected);
        }
        match command {
            Command::Identify => unreachable!("handled above"),
            Command::ReadMixer => self.read_mixer(),
            Command::Set { param: Param::Status, .. } => return Err(Refusal::OutOfRange),
            Command::Set { strip, param, value } => self.set(strip, param, value)?,
            Command::Track { track, status } => {
                if track >= 16 {
                    return Err(Refusal::OutOfRange);
                }
                self.set(Strip::Track(track), Param::Status, status.to_register())?;
            }
            Command::Transport { action, confirmed } => self.transport(action, confirmed)?,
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
        let known = &mut self.state.strips[strip.index()];
        if known.get(param) == Value::Unknown {
            return Err(Refusal::ValueUnknown);
        }
        known.set(param, Value::Sent(value));
        let change = &mut self.changes[strip.index()][param as usize];
        change.pending = Some(value);
        change.check_due = false;
        Ok(())
    }

    fn transport(&mut self, action: Mmc, confirmed: bool) -> Result<(), Refusal> {
        if matches!(action, Mmc::Recall(8..) | Mmc::Store(8..)) {
            return Err(Refusal::OutOfRange);
        }
        if matches!(action, Mmc::Record | Mmc::Store(_)) && !confirmed {
            return Err(Refusal::NeedsConfirmation);
        }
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
            Mmc::Record => (Some(Motion::Recording), "Record sent to the armed tracks."),
            Mmc::PunchOut => (Some(Motion::Playing), "Punch out sent."),
            Mmc::LocateZero => (Some(Motion::Stopped), "Return to zero sent."),
            Mmc::Recall(_) => (None, "Locator recall sent."),
            Mmc::Store(_) => (None, "Locator store sent."),
        };
        if let Some(motion) = motion {
            self.state.motion = motion;
            self.mtc_motion = false;
        }
        self.commanded = Some(self.now);
        self.state.notice = notice.into();
        Ok(())
    }

    fn read_mixer(&mut self) {
        let data = |addr, count| Ask::Data { addr, count };
        let mut reads = vec![data(METER_SWITCH, 1), data(SONG_NAME, 13)];
        reads.extend(Param::ALL.map(Self::read_group));
        for read in reads {
            self.ask(read);
        }
        self.next_refresh = self.now + REFRESH_EVERY;
    }

    /// One parameter of every strip.
    fn read_group(param: Param) -> Ask {
        let addr = Strip::Track(0).address(param).expect("every parameter exists on tracks");
        Ask::Data { addr, count: if param == Param::Status { 16 } else { STRIPS as u16 } }
    }

    fn ask(&mut self, ask: Ask) {
        if !self.asks.contains(&ask) {
            self.asks.push_back(ask);
        }
    }

    // ---- input ----

    pub fn receive(&mut self, bytes: &[u8], now: Duration) {
        self.now = now;
        for byte in bytes {
            if let Some(message) = self.parser.feed(*byte) {
                self.message(message);
            }
        }
    }

    fn message(&mut self, message: Incoming) {
        match message {
            Incoming::Start | Incoming::Continue if self.state.motion != Motion::Recording => {
                self.state.motion = Motion::Playing;
            }
            Incoming::Stop => {
                self.state.motion = Motion::Stopped;
                self.mtc_motion = false;
            }
            Incoming::QuarterFrame(value) => {
                self.last_mtc = Some(self.now);
                if !matches!(self.state.motion, Motion::Recording | Motion::Playing) && !self.just_commanded()
                {
                    self.state.motion = Motion::Playing;
                }
                self.mtc_motion = true;
                if let Some(time) = self.mtc.piece(value) {
                    self.state.timecode = Some(time);
                    self.state.position = None;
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
        if status & 0xF0 != 0xB0 {
            return;
        }
        if let Some((strip, param)) = Strip::from_cc(status & 15, a) {
            let value = match param {
                Param::Status => TrackStatus::from_cc(b).to_register(),
                _ => b,
            };
            // Someone moved the control on the recorder after our last change.
            if self.changes[strip.index()][param as usize].pending.is_none() {
                self.report(strip, param, value);
            }
        }
    }

    fn report(&mut self, strip: Strip, param: Param, value: u8) {
        let valid = match param {
            Param::Status => TrackStatus::from_register(value).is_some(),
            _ => param.range().contains(&value),
        };
        if valid {
            self.state.strips[strip.index()].set(param, Value::Reported(value));
            self.changes[strip.index()][param as usize].check_due = false;
        }
    }

    fn reply(&mut self, reply: Reply) {
        match reply {
            Reply::Identity(identity) => self.identified(identity),
            Reply::Timecode(time) => self.state.timecode = Some(time),
            Reply::Remote(data) => self.remote_reply(&data),
            Reply::Data { addr, data } => {
                for (i, value) in data.iter().enumerate() {
                    self.register(addr.offset(i as u16), *value);
                }
                self.answered(addr, data.len());
                self.heard();
            }
        }
    }

    fn heard(&mut self) {
        if self.state.link == Link::Silent && self.state.identity.is_some() {
            self.state.notice = "The recorder is answering again.".into();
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
        if self.state.link == Link::Online && identity.is_vs1680() {
            self.state.notice = "The recorder left one question unanswered.".into();
            return;
        }
        if !identity.is_vs1680() {
            self.state.identity = Some(identity);
            self.state.link = Link::Silent;
            self.state.notice = "Another device answered. This program needs a Roland VS-1680.".into();
            self.next_probe = self.now + PROBE_EVERY;
            return;
        }
        self.state.device = identity.device;
        self.state.notice = format!("VS-1680 connected, Device ID {}.", identity.device + 1);
        self.state.identity = Some(identity);
        self.state.link = Link::Online;
        self.read_mixer();
    }

    fn remote_reply(&mut self, data: &[u8]) {
        let asked = self.outstanding.as_ref().filter(|o| o.ask == Ask::Position).map(|o| o.sent);
        let (Some(sent), [0x42, rest @ ..]) = (asked, data) else {
            return;
        };
        let Some((digits, _)) = rest.split_first_chunk::<4>() else {
            return;
        };
        self.outstanding = None;
        self.heard();
        let Some(sample_rate) = self.sample_rate else {
            return;
        };
        let position = Position { blocks: Position::blocks_from(digits), sample_rate };
        self.state.timecode = None;
        let before = self.state.position.replace(position).zip(self.position_at.replace(sent));
        // The reply describes the recorder when it was asked, so judge motion
        // only from two reports that both follow the last command.
        let Some((before, asked)) = before else {
            return;
        };
        if self.commanded.is_some_and(|at| asked < at + MOTION_HOLD) {
            return;
        }
        let moved = position.seconds() - before.seconds();
        let speed = moved / (sent - asked).as_secs_f64();
        self.state.motion = match self.state.motion {
            _ if moved == 0.0 => Motion::Stopped,
            // Reply times vary, so accept a wide band around normal speed.
            Motion::Recording if (0.3..2.0).contains(&speed) => Motion::Recording,
            _ if (0.3..2.0).contains(&speed) => Motion::Playing,
            _ => Motion::Shuttling,
        };
    }

    fn register(&mut self, addr: Addr, value: u8) {
        if let Some(i) = addr.distance(SONG_NAME).filter(|i| *i < 12) {
            if (0x20..0x7F).contains(&value) {
                self.song[i as usize] = value;
            }
            if i == 11 {
                self.state.song = Some(String::from_utf8_lossy(&self.song).trim_end().into());
            }
        } else if addr == SONG_RATE {
            self.sample_rate = Position::sample_rate(value);
        } else if addr == METER_SWITCH {
            if value <= 1 && self.meters.pending.is_none() {
                self.state.meters_on = Value::Reported(value);
                self.meters.check_due = false;
            }
        } else if let Some((strip, param)) = Strip::locate(addr) {
            // A reply to a question older than our last change is out of date.
            let change = self.changes[strip.index()][param as usize];
            let asked = self.outstanding.as_ref().map_or(self.now, |o| o.sent);
            if change.pending.is_some() || change.sent.is_some_and(|at| at >= asked) {
                return;
            }
            let before = self.state.strips[strip.index()].get(param);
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
        }
    }

    /// Ticks off the bytes of the outstanding read.
    fn answered(&mut self, start: Addr, len: usize) {
        let Some(open) = &mut self.outstanding else {
            return;
        };
        let Ask::Data { addr, .. } = open.ask else {
            return;
        };
        for i in 0..len {
            if let Some(slot) =
                start.offset(i as u16).distance(addr).and_then(|d| open.got.get_mut(d as usize))
            {
                *slot = true;
            }
        }
        if open.got.iter().all(|g| *g) {
            self.outstanding = None;
        }
    }

    // ---- output ----

    /// Messages to send now, in order.
    pub fn poll(&mut self, now: Duration) -> Vec<Vec<u8>> {
        self.now = now;
        if self.state.link == Link::Lost {
            return Vec::new();
        }
        let mut out: Vec<_> = self.urgent.drain(..).collect();
        self.send_changes(&mut out);
        self.schedule();
        self.send_ask(&mut out);
        out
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
        for strip in Strip::all() {
            for param in Param::ALL {
                let slot = (strip.index(), param as usize);
                let change = self.changes[slot.0][slot.1];
                let Some(value) = change.pending else {
                    continue;
                };
                if let Some((channel, cc)) = strip.cc(param) {
                    if change.sent.is_some_and(|at| self.now - at < CONTROL_GAP) {
                        continue;
                    }
                    let value = match param {
                        Param::Status => TrackStatus::from_register(value).map_or(32, TrackStatus::to_cc),
                        _ => value,
                    };
                    out.push(vec![0xB0 | channel, cc, value]);
                } else if let Some(addr) = strip.address(param).filter(|_| self.may_write()) {
                    out.push(dt1(device, addr, &[value]));
                    self.last_write = Some(self.now);
                } else {
                    continue;
                }
                self.changes[slot.0][slot.1] =
                    Change { pending: None, sent: Some(self.now), check_due: true };
            }
        }
    }

    /// Queues read-backs, position requests and probes that have come due.
    fn schedule(&mut self) {
        let due = |c: &Change, now: Duration| {
            c.check_due && c.pending.is_none() && c.sent.is_some_and(|at| now - at >= SETTLE)
        };
        if self.state.link == Link::Online {
            for strip in Strip::all() {
                for param in Param::ALL {
                    if !due(&self.changes[strip.index()][param as usize], self.now) {
                        continue;
                    }
                    self.changes[strip.index()][param as usize].check_due = false;
                    // Neighbours can be linked as a stereo pair, so read both.
                    let pair = match strip {
                        Strip::Track(n) => Strip::Track(n & !1),
                        Strip::Input(n) => Strip::Input(n & !1),
                    };
                    if let Some(addr) = pair.address(param) {
                        self.ask(Ask::Data { addr, count: 2 });
                    }
                }
            }
            if due(&self.meters, self.now) {
                self.meters.check_due = false;
                self.ask(Ask::Data { addr: METER_SWITCH, count: 1 });
            }
        }
        let mtc = self.last_mtc.is_some_and(|at| self.now - at < MTC_FRESH);
        if !mtc && self.mtc_motion {
            self.mtc_motion = false;
            self.state.motion = Motion::Stopped;
        }
        if self.outstanding.is_some() || !self.asks.is_empty() {
            return;
        }
        match self.state.link {
            Link::Silent if self.now >= self.next_probe => self.asks.push_back(Ask::Identity),
            Link::Online if !mtc && self.now >= self.next_position => {
                self.asks.push_back(Ask::Position);
            }
            // Leave the cable alone while the recorder writes audio.
            Link::Online if self.now >= self.next_refresh && self.state.motion != Motion::Recording => {
                self.asks.push_back(Self::read_group(Param::ALL[self.refresh]));
                self.refresh = (self.refresh + 1) % Param::ALL.len();
                self.next_refresh = self.now + REFRESH_EVERY;
            }
            _ => {}
        }
    }

    fn silent(&mut self) {
        self.asks.clear();
        self.state.link = Link::Silent;
        self.state.motion = Motion::Unknown;
        self.state.notice = SILENT.into();
        self.next_probe = self.now + PROBE_EVERY;
    }

    fn send_ask(&mut self, out: &mut Vec<Vec<u8>>) {
        let attempt = match &self.outstanding {
            Some(open) if self.now - open.sent < REPLY_TIMEOUT => return,
            Some(open) => {
                let (ask, attempt) = (open.ask, open.attempt);
                self.outstanding = None;
                let limit = match (ask, self.state.link) {
                    (Ask::Identity, Link::Connecting) => IDENTITY_ATTEMPTS,
                    (Ask::Identity, _) => 1,
                    _ => ATTEMPTS,
                };
                if attempt < limit {
                    self.asks.push_front(ask);
                    attempt + 1
                } else if ask == Ask::Identity {
                    self.silent();
                    return;
                } else {
                    // One unanswered question does not mean the recorder is gone.
                    self.asks.push_front(Ask::Identity);
                    1
                }
            }
            None => 1,
        };
        let Some(ask) = self.asks.pop_front() else {
            return;
        };
        let device = self.state.device;
        let (message, count) = match ask {
            Ask::Identity => (identity_request(None), 0),
            Ask::Data { addr, count } => (rq1(device, addr, count), usize::from(count)),
            Ask::Position => (remote(device, &[4]), 0),
        };
        if ask == Ask::Position {
            let moving = !matches!(self.state.motion, Motion::Stopped | Motion::Unknown);
            self.next_position = self.now + if moving { POSITION_MOVING } else { POSITION_EVERY };
        }
        out.push(message);
        self.outstanding = Some(Outstanding { ask, sent: self.now, attempt, got: vec![false; count] });
    }
}
