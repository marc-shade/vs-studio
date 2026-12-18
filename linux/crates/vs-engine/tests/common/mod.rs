use std::{collections::BTreeMap, time::Duration};
use vs_engine::Engine;
use vs_proto::{Addr, Bus, Param, SendPart, dt1};

pub const DEVICE: u8 = 0x10;
pub const IDENTITY: [u8; 15] = [0xF0, 0x7E, 0x10, 6, 2, 0x41, 0x0E, 1, 0, 0, 0, 0, 2, 2, 0xF7];

/// A recorder that answers reads from a register table, with a fixed delay.
pub struct Bench {
    pub engine: Engine,
    pub registers: BTreeMap<[u8; 3], u8>,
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
        for bus in Bus::ALL {
            fill(Param::Send(bus, SendPart::Pan).base(), 26, 64);
        }
        for (i, c) in b"Tobias01    \x00".iter().enumerate() {
            registers.insert(Addr::new(1, 0, i as u8).bytes(), *c);
        }
        Self {
            engine: Engine::new(0x10),
            registers,
            now: Duration::ZERO,
            sent: Vec::new(),
            answering: true,
            device: DEVICE,
            delay: Duration::from_millis(10),
            looks_late: false,
            position: 0.0,
            speed: 0.0,
            replies: Vec::new(),
        }
    }

    pub fn online() -> Self {
        let mut bench = Self::new();
        bench.engine.connected(bench.now);
        bench.run(2000);
        assert_eq!(bench.engine.state().link, vs_engine::Link::Online);
        bench.sent.clear();
        bench
    }

    /// Advances one millisecond at a time.
    pub fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.now += Duration::from_millis(1);
            self.position += self.speed;
            for message in self.engine.poll(self.now) {
                if let Some(reply) = self.answer(&message).filter(|_| self.answering) {
                    self.replies.push((self.now + self.delay, reply));
                }
                self.sent.push((self.now, message));
            }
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
            [0xF0, 0x41, _, 0, 0x0E, 0x11, a, b, c, _, n1, n0, _, 0xF7] => {
                let start = Addr::new(*a, *b, *c);
                let n = u16::from(*n1) * 128 + u16::from(*n0);
                let data: Option<Vec<u8>> =
                    (0..n).map(|i| self.registers.get(&start.offset(i).bytes()).copied()).collect();
                data.map(|d| dt1(device, start, &d))
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, 5, 0, 0, 4, ..] => Some(self.position_reply()),
            [0xF0, 0x41, _, 0, 0x0E, 0x12, a, b, c, data @ .., _, 0xF7] => {
                for (i, v) in data.iter().enumerate() {
                    self.registers.insert(Addr::new(*a, *b, *c).offset(i as u16).bytes(), *v);
                }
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
        let refresh = |m: &[u8]| m.len() > 11 && m[5] == 0x11 && (m[6] != 2 || m[11] >= 16);
        self.sent.iter().map(|(_, m)| &m[..]).filter(|m| !m.starts_with(&position) && !refresh(m)).collect()
    }
}
