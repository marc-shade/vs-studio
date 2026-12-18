use std::fmt;

/// A 21-bit parameter address, written as three seven-bit bytes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Addr(u32);

impl Addr {
    pub const fn new(block: u8, bank: u8, offset: u8) -> Self {
        Self(((block & 127) as u32) << 14 | ((bank & 127) as u32) << 7 | (offset & 127) as u32)
    }

    /// The address `n` bytes further on, carrying into the bank and block.
    pub const fn offset(self, n: u16) -> Self {
        Self((self.0 + n as u32) & 0x1F_FFFF)
    }

    /// How far this address lies after `start`, if it does.
    pub fn distance(self, start: Self) -> Option<u32> {
        self.0.checked_sub(start.0)
    }

    pub const fn bytes(self) -> [u8; 3] {
        [
            (self.0 >> 14) as u8,
            (self.0 >> 7) as u8 & 127,
            self.0 as u8 & 127,
        ]
    }
}

impl fmt::Debug for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.bytes();
        write!(f, "{a:02X} {b:02X} {c:02X}")
    }
}
