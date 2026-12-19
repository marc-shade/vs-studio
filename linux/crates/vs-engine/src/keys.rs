//! Which keys and pedals a device was told to hold down.

const SUSTAIN: u8 = 64;

/// Counts the strikes of every key, so that a key struck twice is released
/// twice, and knows the sustain pedal of every channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    /// More strikes of one key than a song has events, so that every one of
    /// them gets its release.
    down: [[u32; 128]; 16],
    /// One bit a channel.
    pedals: u16,
}

impl Default for Keys {
    fn default() -> Self {
        Self { down: [[0; 128]; 16], pedals: 0 }
    }
}

impl Keys {
    /// Takes note of a channel message. False for the release of a key or
    /// pedal that is not down, which nobody needs to hear.
    pub fn follow(&mut self, message: &[u8]) -> bool {
        let [status @ 0x80..=0xBF, a @ ..128, b] = *message else { return true };
        let channel = usize::from(status & 15);
        let strikes = &mut self.down[channel][usize::from(a)];
        match status & 0xF0 {
            0x90 if b > 0 => *strikes = strikes.saturating_add(1),
            0x80 | 0x90 => {
                let down = *strikes > 0;
                *strikes = strikes.saturating_sub(1);
                return down;
            }
            0xB0 if a == SUSTAIN => {
                let down = self.pedals >> channel & 1 == 1;
                self.pedals = self.pedals & !(1 << channel) | u16::from(b >= 64) << channel;
                return down || b >= 64;
            }
            _ => {}
        }
        true
    }

    pub fn is_down(&self, channel: u8, key: u8) -> bool {
        self.down
            .get(usize::from(channel))
            .and_then(|keys| keys.get(usize::from(key)))
            .is_some_and(|n| *n > 0)
    }

    /// Whether the message releases a key or a pedal that is down.
    pub fn ends(&self, message: &[u8]) -> bool {
        match *message {
            [status @ 0x80..=0x9F, key, velocity] => {
                (status < 0x90 || velocity == 0) && self.is_down(status & 15, key)
            }
            [status @ 0xB0..=0xBF, SUSTAIN, ..64] => self.pedals >> (status & 15) & 1 == 1,
            _ => false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pedals == 0 && self.down.iter().flatten().all(|strikes| *strikes == 0)
    }

    /// The messages that end what is down on the channels that match: one
    /// release for every strike, and the pedal.
    pub fn release(&mut self, channels: impl Fn(u8) -> bool) -> Vec<[u8; 3]> {
        self.release_if(|channel, _| if channels(channel) { 0 } else { u32::MAX })
    }

    /// The same for the strikes and pedals that `other` does not hold down
    /// as well: a key struck twice here and once there is released once.
    pub fn release_without(&mut self, other: &Self) -> Vec<[u8; 3]> {
        self.release_if(|channel, key| match key {
            Some(key) => other.down[usize::from(channel)][usize::from(key)],
            None => u32::from(other.pedals >> channel & 1 == 1),
        })
    }

    /// `keep` gets a channel and a key, or no key for the pedal, and says how
    /// many strikes stay down; for the pedal, 1 if it stays down.
    fn release_if(&mut self, keep: impl Fn(u8, Option<u8>) -> u32) -> Vec<[u8; 3]> {
        let mut out = Vec::new();
        for (channel, keys) in (0..).zip(&mut self.down) {
            for (key, strikes) in (0..).zip(keys) {
                let ended = strikes.saturating_sub(keep(channel, Some(key)));
                *strikes -= ended;
                out.extend((0..ended).map(|_| [0x80 | channel, key, 0]));
            }
            if self.pedals >> channel & 1 == 1 && keep(channel, None) == 0 {
                self.pedals &= !(1 << channel);
                out.push([0xB0 | channel, SUSTAIN, 0]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_strike_and_pedal_is_ended_once() {
        let mut keys = Keys::default();
        for message in [[0x90, 60, 100], [0x90, 60, 90], [0x91, 61, 1], [0xB1, 64, 127]] {
            assert!(keys.follow(&message));
        }
        assert!(keys.follow(&[0xC0, 5]) && keys.follow(&[0x90, 60, 0]));
        assert!(!keys.follow(&[0x80, 62, 0]) && !keys.follow(&[0x92, 60, 0]), "they are not down");
        assert!(!keys.follow(&[0xB2, 64, 63]), "nor is that pedal");
        assert!(keys.is_down(0, 60) && !keys.is_down(0, 61) && !keys.is_down(16, 60) && !keys.is_empty());
        assert_eq!(keys.release(|channel| channel == 1), [[0x81, 61, 0], [0xB1, 64, 0]]);
        let mut other = Keys::default();
        other.follow(&[0x90, 60, 1]);
        assert_eq!(keys.release_without(&other), [[0; 3]; 0]);
        assert_eq!(keys.release(|_| true), [[0x80, 60, 0]]);
        assert!(keys.is_empty());
    }

    #[test]
    fn many_strikes_of_one_key_are_all_released() {
        let mut keys = Keys::default();
        (0..300).for_each(|_| assert!(keys.follow(&[0x90, 60, 100])));
        assert_eq!(keys.release(|_| true), [[0x80, 60, 0]; 300]);
    }

    #[test]
    fn a_pedal_is_lifted_once() {
        let mut keys = Keys::default();
        assert!(keys.follow(&[0xB3, 64, 127]) && keys.follow(&[0xB3, 64, 100]));
        assert!(keys.follow(&[0xB3, 64, 0]) && !keys.follow(&[0xB3, 64, 10]));
    }

    #[test]
    fn strikes_that_the_other_holds_too_stay_down() {
        let (mut keys, mut other) = (Keys::default(), Keys::default());
        for message in [[0x90, 60, 1], [0x90, 60, 1], [0x90, 60, 1], [0x91, 62, 1], [0xB2, 64, 127]] {
            keys.follow(&message);
        }
        other.follow(&[0x90, 60, 1]);
        other.follow(&[0xB2, 64, 127]);
        assert_eq!(keys.release_without(&other), [[0x80, 60, 0], [0x80, 60, 0], [0x81, 62, 0]]);
        assert_eq!(keys.release(|_| true), [[0x80, 60, 0], [0xB2, 64, 0]]);
    }
}
