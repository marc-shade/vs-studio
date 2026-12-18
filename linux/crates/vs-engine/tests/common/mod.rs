use std::{collections::BTreeMap, time::Duration};
use vs_engine::Engine;
use vs_proto::{Addr, dt1};

pub const DEVICE: u8 = 0x10;
pub const IDENTITY: [u8; 15] = [0xF0, 0x7E, 0x10, 6, 2, 0x41, 0x0E, 1, 0, 0, 0, 0, 2, 2, 0xF7];

/// A recorder that answers reads from a register table, with a fixed delay.
pub struct Bench {
    pub engine: Engine,
    pub registers: BTreeMap<[u8; 3], u8>,
    pub now: Duration,
    pub sent: Vec<(Duration, Vec<u8>)>,
    pub answering: bool,
    pub delay: Duration,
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
        fill(Addr::new(2, 15, 0x20), 58, 0);
        fill(Addr::new(2, 0, 0x60), 26, 0);
        fill(Addr::new(2, 17, 0x40), 26, 0);
        fill(Addr::new(0, 6, 0x55), 1, 0);
        for (i, c) in b"Tobias01    \x00".iter().enumerate() {
            registers.insert(Addr::new(1, 0, i as u8).bytes(), *c);
        }
        Self {
            engine: Engine::new(0x10),
            registers,
            now: Duration::ZERO,
            sent: Vec::new(),
            answering: true,
            delay: Duration::from_millis(10),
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
                let (_, reply) = self.replies.remove(0);
                self.engine.receive(&reply, self.now);
            }
        }
    }

    fn answer(&mut self, m: &[u8]) -> Option<Vec<u8>> {
        match m {
            [0xF0, 0x7E, _, 6, 1, 0xF7] => Some(IDENTITY.to_vec()),
            [0xF0, 0x41, _, 0, 0x0E, 0x11, a, b, c, _, n1, n0, _, 0xF7] => {
                let start = Addr::new(*a, *b, *c);
                let n = u16::from(*n1) * 128 + u16::from(*n0);
                let data: Option<Vec<u8>> =
                    (0..n).map(|i| self.registers.get(&start.offset(i).bytes()).copied()).collect();
                data.map(|d| dt1(DEVICE, start, &d))
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, 5, 0, 0, 4, ..] => {
                let p = self.position as u32;
                let digit = |shift: u32| (p >> shift) as u8 & 127;
                let data = [0x42, digit(21), digit(14), digit(7), digit(0), 0, 0, 0, 0];
                Some(dt1(DEVICE, Addr::new(5, 0, 0), &data))
            }
            [0xF0, 0x41, _, 0, 0x0E, 0x12, a, b, c, v, _, 0xF7] => {
                self.registers.insert([*a, *b, *c], *v);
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

    /// Everything sent except the reads that run all the time: the position,
    /// and one parameter of every strip each second.
    pub fn messages(&self) -> Vec<&[u8]> {
        let position = [0xF0, 0x41, DEVICE, 0, 0x0E, 0x12, 5, 0, 0, 4];
        let group = |m: &[u8]| m.len() > 11 && m[5] == 0x11 && m[6] == 2 && m[11] >= 16;
        self.sent.iter().map(|(_, m)| &m[..]).filter(|m| !m.starts_with(&position) && !group(m)).collect()
    }
}
