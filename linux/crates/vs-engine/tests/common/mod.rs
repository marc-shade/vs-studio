use std::{collections::BTreeMap, time::Duration};
use vs_engine::Engine;
use vs_proto::{Addr, Algorithm, Bus, EQ_MODE, Param, SendPart, Unit, UnitParam, dt1};

pub const DEVICE: u8 = 0x10;
pub const IDENTITY: [u8; 15] = [0xF0, 0x7E, 0x10, 6, 2, 0x41, 0x0E, 1, 0, 0, 0, 0, 2, 2, 0xF7];

/// What a unit's registers hold after it loaded an algorithm.
fn load(registers: &mut BTreeMap<[u8; 3], u8>, unit: Unit, number: u8) {
    let algorithm = &Algorithm::all()[usize::from(number)];
    let mut set = |at: u8, value| registers.insert(unit.addr().offset(at.into()).bytes(), value);
    (0..128).for_each(|at| _ = set(at, 0));
    set(1, number);
    for (i, c) in format!("{:<12}", algorithm.name).bytes().take(12).enumerate() {
        set(2 + i as u8, c);
    }
    let mut pairs = BTreeMap::new();
    for field in &algorithm.fields {
        let pair = pairs.entry(field.pair()).or_insert([0; 2]);
        *pair = field.encode(field.low.max(0), *pair);
    }
    for (at, pair) in pairs {
        set(at, pair[0]);
        set(at + 1, pair[1]);
    }
}

/// A recorder that answers reads from a register table, with a fixed delay.
pub struct Bench {
    pub engine: Engine,
    pub registers: BTreeMap<[u8; 3], u8>,
    /// Effect units that do not answer.
    pub missing: Vec<Unit>,
    pub now: Duration,
    pub sent: Vec<(Duration, Vec<u8>)>,
    pub answering: bool,
    /// Its own Device ID. It ignores questions to another one.
    pub device: u8,
    pub delay: Duration,
    /// Reads its position when it answers, not when it was asked.
    pub looks_late: bool,
    /// Position in blocks and blocks added each millisecond.
    pub position: f64,
    pub speed: f64,
    /// The real recorder answers a position request with a refusal while it
    /// plays, with the code 1 for "busy", and with the position while it stands
    /// or winds. This bench gives the position always, unless a code is set.
    pub refuses_while_playing: Option<u8>,
    /// Whether every remote answer ends with a "complete", as from the real
    /// recorder.
    pub closes: bool,
    /// As the model of the recorder: it closes only what can come in parts.
    pub closes_waves_only: bool,
    /// Edits received, and what it says to them.
    pub edits: Vec<Vec<u8>>,
    pub edit_answer: Vec<u8>,
    /// Waveform packets it leaves out.
    pub lost_packets: Vec<u16>,
    /// Writes that start at these addresses change nothing.
    pub deaf_to: Vec<Addr>,
    /// How long it takes until a written value is the one it reports.
    pub write_delay: Duration,
    writes: Vec<(Duration, Addr, Vec<u8>)>,
    /// What the song played.
    pub played: Vec<(Duration, vs_engine::Played)>,
    replies: Vec<(Duration, Vec<u8>)>,
}

#[allow(dead_code)] // Each test file uses its own part of this.
impl Bench {
    pub fn new() -> Self {
        let mut registers = BTreeMap::new();
        let mut fill = |start: Addr, n: u16, v: u8| {
            (0..n).for_each(|i| {
                registers.insert(start.offset(i).bytes(), v);
            });
        };
        fill(Addr::new(2, 6, 0x20), 26, 100);
        fill(Addr::new(2, 6, 0x60), 26, 64);
        fill(Addr::new(2, 0, 0), 16, 1);
        // V-Tracks, then the busses with the gaps between their inputs.
        fill(Addr::new(2, 0, 0x10), 16, 0);
        fill(Addr::new(2, 7, 0x20), 512, 0);
        fill(Addr::new(2, 15, 0x20), 58, 0);
        fill(Addr::new(2, 0, 0x60), 26, 0);
        fill(Addr::new(2, 17, 0x40), 26, 0);
        fill(Addr::new(0, 6, 0x55), 1, 0);
        // EQ and inserts, then sends. The registers between groups answer 0.
        fill(Addr::new(2, 1, 0x20), 5 * 128, 0);
        fill(Addr::new(2, 11, 0x20), 3 * 128 + 96, 0);
        // Effects: registers no algorithm uses answer 0 too.
        fill(Addr::new(2, 16, 0x3F), 67, 0);
        fill(UnitParam::Insert.address(Unit::Fx1), 33, 0);
        fill(Param::Link.base(), 26, 0);
        fill(EQ_MODE, 1, 1);
        for unit in Unit::ALL {
            fill(unit.addr(), 128, 0);
            fill(UnitParam::Return.address(unit), 1, 100);
            fill(UnitParam::InsertSend.address(unit), 2, 7);
        }
        for bus in Bus::ALL {
            fill(Param::Send(bus, SendPart::Pan).base(), 26, 64);
        }
        for (i, c) in b"Tobias01    \x00".iter().enumerate() {
            registers.insert(Addr::new(1, 0, i as u8).bytes(), *c);
        }
        // Four songs on the disk, and the MIDI settings of the real recorder.
        let settings = [(0x13, 0x10), (0x14, 0), (0x15, 1), (0x16, 1), (0x1D, 1), (0x20, 2)];
        for (at, value) in settings.map(|(at, v)| ([0, 0, at], v)).into_iter().chain([
            ([0, 6, 0x4A], 2),
            ([1, 0, 0x22], 0),
            ([1, 0, 0x23], 4),
        ]) {
            registers.insert(at, value);
        }
        for unit in Unit::ALL {
            load(&mut registers, unit, if matches!(unit, Unit::Fx1 | Unit::Fx3) { 0 } else { 1 });
        }
        Self {
            engine: Engine::new(0x10),
            registers,
            missing: Vec::new(),
            now: Duration::ZERO,
            sent: Vec::new(),
            answering: true,
            device: DEVICE,
            delay: Duration::from_millis(10),
            looks_late: false,
            position: 0.0,
            speed: 0.0,
            refuses_while_playing: None,
            closes: true,
            closes_waves_only: false,
            edits: Vec::new(),
            edit_answer: vec![0x40],
            lost_packets: Vec::new(),
            deaf_to: Vec::new(),
            write_delay: Duration::ZERO,
            writes: Vec::new(),
            played: Vec::new(),
            replies: Vec::new(),
        }
    }

    pub fn online() -> Self {
        let mut bench = Self::new();
        bench.start();
        bench
    }

    /// Connects and reads everything.
    pub fn start(&mut self) {
        self.engine.connected(self.now);
        self.run(2000);
        assert_eq!(self.engine.state().link, vs_engine::Link::Online);
        self.sent.clear();
    }

    /// Advances one millisecond at a time.
    pub fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.now += Duration::from_millis(1);
            self.position += self.speed;
            while self.writes.first().is_some_and(|(at, ..)| *at <= self.now) {
                let (_, start, data) = self.writes.remove(0);
                for (i, v) in data.iter().enumerate() {
                    self.registers.insert(start.offset(i as u16).bytes(), *v);
                }
            }
            for message in self.engine.poll(self.now) {
                if let Some(reply) = self.answer(&message).filter(|_| self.answering) {
                    // An audio command is not answered before it and its answer have crossed the cable.
                    let audio = message.len() > 6 && message[1] == 0x41 && message[6] == 5;
                    let cable = Duration::from_micros(320) * (message.len() + reply.len()) as u32;
                    let delay = if audio { self.delay.max(cable) } else { self.delay };
                    self.replies.push((self.now + delay, reply));
                }
                self.sent.push((self.now, message));
            }
            let now = self.now;
            self.played.extend(self.engine.played().into_iter().map(|p| (now, p)));
            while self.replies.first().is_some_and(|(at, _)| *at <= self.now) {
                let (_, mut reply) = self.replies.remove(0);
                if self.looks_late && reply[5..7] == [0x12, 5] {
                    reply = self.position_reply();
                }
                self.engine.receive(&reply, self.now);
            }
        }
    }

    fn answer(&mut self, m: &[u8]) -> Option<Vec<u8>> {
        let device = self.device;
        match m {
            [0xF0, 0x7E, _, 6, 1, 0xF7] => {
                let mut identity = IDENTITY.to_vec();
                identity[2] = device;
                Some(identity)
            }
            [0xF0, 0x41, id, ..] if *id != device => None,
            [0xF0, 0x41, _, _, _, _, 4, unit, ..]
                if self.missing.contains(&Unit::ALL[usize::from(*unit)]) =>
            {
                None
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, 4, unit, 0, 0, number, _, 0xF7] => {
                load(&mut self.registers, Unit::ALL[usize::from(*unit)], *number);
                None
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x11, a, b, c, _, n1, n0, _, 0xF7] => {
                let start = Addr::new(*a, *b, *c);
                let n = u16::from(*n1) * 128 + u16::from(*n0);
                let data: Option<Vec<u8>> =
                    (0..n).map(|i| self.registers.get(&start.offset(i).bytes()).copied()).collect();
                data.map(|d| dt1(device, start, &d))
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, 5, 0, 0, data @ .., _, 0xF7] => self.remote(data),
            [0xF0, 0x41, _, 0, 0x0E, 0x12, a, b, c, ..] if self.deaf_to.contains(&Addr::new(*a, *b, *c)) => {
                None
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, a, b, c, data @ .., _, 0xF7] => {
                self.writes.push((self.now + self.write_delay, Addr::new(*a, *b, *c), data.to_vec()));
                None
            }
            // One patch for each program: its algorithm and a name.
            [s @ 0xC0..=0xC3, program] => {
                let unit = Unit::ALL[usize::from(s & 15)];
                load(&mut self.registers, unit, program % 36);
                for (i, c) in format!("Patch {program:<6}").bytes().enumerate() {
                    self.registers.insert(unit.addr().offset(2 + i as u16).bytes(), c);
                }
                None
            }
            [s @ 0xBB..=0xBE, 68, v] => {
                let unit = Unit::ALL[usize::from(s & 15) - 11];
                self.registers.insert(UnitParam::Return.address(unit).bytes(), *v);
                None
            }
            [s @ 0xB0..=0xBF, cc, v] => {
                let (strip, param) = vs_proto::Strip::from_cc(s & 15, *cc)?;
                let v = match param {
                    vs_proto::Param::Status => vs_proto::TrackStatus::from_cc(*v).to_register(),
                    _ => *v,
                };
                self.registers.insert(strip.address(param)?.bytes(), v);
                None
            }
            _ => None,
        }
    }

    fn remote(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        let number = |d: &[u8]| d.iter().fold(0u32, |n, b| n * 128 + u32::from(*b));
        let frame = |d: &[u8]| dt1(DEVICE, Addr::new(5, 0, 0), d);
        let plays = self.speed > 0.5 && self.speed < 4.5;
        if let (4, Some(code)) = (data[0], self.refuses_while_playing.filter(|_| plays)) {
            return Some(frame(&[0x41, code]));
        }
        let mut out = match data[0] {
            4 => self.position_reply(),
            0x0C => {
                let mut name = format!("Take {}", number(&data[1..3])).into_bytes();
                name.resize(16, b' ');
                frame(&[&[0x45, data[1], data[2]], &name[..]].concat())
            }
            0x10 => frame(&[0x48, data[1], data[2], 0, 0, 1, 0, 0, 5, 0, 1, data[2]]),
            0x0A => {
                let (start, length) = (number(&data[3..7]), number(&data[7..11]));
                let (step, size) = (number(&data[11..13]), number(&data[13..15]) as usize - 5);
                let points: Vec<u8> =
                    (0..length.div_ceil(step)).map(|i| ((start / step + i) % 128) as u8).collect();
                let packets = points
                    .chunks(size)
                    .enumerate()
                    .filter(|(i, _)| !self.lost_packets.contains(&(*i as u16)));
                packets
                    .flat_map(|(i, p)| frame(&[&[0x43, data[1], data[2], 0, i as u8], p].concat()))
                    .collect()
            }
            _ => {
                self.edits.push(data.into());
                return (!self.edit_answer.is_empty()).then(|| frame(&self.edit_answer));
            }
        };
        if self.closes && (data[0] == 0x0A || !self.closes_waves_only) {
            out.extend(frame(&[0x40]));
        }
        Some(out)
    }

    fn position_reply(&self) -> Vec<u8> {
        let p = self.position as u32;
        let digit = |shift: u32| (p >> shift) as u8 & 127;
        let data = [0x42, digit(21), digit(14), digit(7), digit(0), 0, 0, 0, 0];
        dt1(self.device, Addr::new(5, 0, 0), &data)
    }

    /// Arms tracks on the recorder and lets the engine check them.
    pub fn arm(&mut self, tracks: u16) {
        for track in (0..16).filter(|t| tracks & 1 << t != 0) {
            self.registers.insert([2, 0, track], 2);
        }
        self.engine.command(vs_engine::Command::ReadTracks, self.now).unwrap();
        self.run(100);
        assert!(self.engine.state().tracks_checked);
    }

    /// Everything sent except the reads that run all the time: the position,
    /// the song, the meter switch and one parameter of every strip.
    pub fn messages(&self) -> Vec<&[u8]> {
        let position = [0xF0, 0x41, DEVICE, 0, 0x0E, 0x12, 5, 0, 0, 4];
        let refresh = |m: &[u8]| m.len() > 11 && m[5] == 0x11 && (m[6] != 2 || m[11] >= 12);
        self.sent.iter().map(|(_, m)| &m[..]).filter(|m| !m.starts_with(&position) && !refresh(m)).collect()
    }
}
