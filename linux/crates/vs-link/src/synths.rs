//! The ports of the keyboard and the synthesizers.

use crate::{
    port::{Input, Output, PortInfo},
    settings::Settings,
    worker::Event,
};
use std::{collections::BTreeMap, sync::mpsc::Sender};
use vs_engine::Played;

/// Which keys a port was told to hold down, one bit each.
#[derive(Default)]
pub(crate) struct Keys([u128; 16]);

impl Keys {
    pub fn follow(&mut self, message: &[u8]) {
        let [status @ 0x80..=0x9F, key, velocity] = *message else { return };
        let keys = &mut self.0[usize::from(status & 15)];
        let bit = 1 << (key & 127);
        *keys = if status >= 0x90 && velocity > 0 { *keys | bit } else { *keys & !bit };
    }

    /// Note-offs for what is still down on the channels that match.
    pub fn release(&mut self, channels: impl Fn(u8) -> bool) -> Vec<[u8; 3]> {
        let mut offs = Vec::new();
        for (channel, keys) in (0..).zip(&mut self.0).filter(|(channel, _)| channels(*channel)) {
            let down = std::mem::take(keys);
            offs.extend((0..128).filter(|key| down >> key & 1 == 1).map(|key| [0x80 | channel, key, 0]));
        }
        offs
    }
}

struct Synth {
    output: Output,
    keys: Keys,
}

/// Ports plugged in now, without the recorder's.
#[derive(Default)]
pub(crate) struct Present {
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
}

#[derive(Default)]
pub(crate) struct Synths {
    open: BTreeMap<String, Synth>,
    keyboard: Option<(String, Input)>,
    /// Tells the keyboard's bytes from those of one that was closed.
    generation: u64,
}

impl Synths {
    /// Opens what is chosen and plugged in, and closes the rest. Returns a
    /// sentence for every choice that cannot be used now. `recorder` is open
    /// already, as the port of that name.
    pub fn look_after(
        &mut self,
        chosen: &Settings,
        present: &Present,
        recorder: Option<&str>,
        events: &Sender<Event>,
    ) -> Vec<String> {
        let mut troubles = Vec::new();
        let on = |name: &str, channel: u8| chosen.synths[usize::from(channel)].as_deref() == Some(name);
        self.open.retain(|name, synth| {
            for off in synth.keys.release(|channel| !on(name, channel)) {
                // A port that fails here is dropped below, when it is gone.
                let _ = synth.output.send(&off);
            }
            let wanted = (0..16).any(|channel| on(name, channel)) && recorder != Some(name);
            wanted && synth.output.is_present(&present.outputs)
        });
        let mut names: Vec<_> = chosen.synths.iter().flatten().collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            if recorder == Some(name) || self.open.contains_key(name) {
                continue;
            }
            match Output::open(name, &present.outputs) {
                Ok(output) => _ = self.open.insert(name.clone(), Synth { output, keys: Keys::default() }),
                Err(why) => troubles.push(why),
            }
        }

        let wanted = chosen.keyboard.as_deref();
        let same = |open: &(String, Input)| wanted == Some(&open.0) && open.1.is_present(&present.inputs);
        self.keyboard = self.keyboard.take().filter(same);
        match wanted {
            // Its notes arrive with the recorder's messages.
            Some(name) if recorder == Some(name) || self.keyboard.is_some() => {}
            Some(name) => {
                self.generation += 1;
                match Input::open(name, &present.inputs, self.generation, events.clone()) {
                    Ok(input) => self.keyboard = Some((name.into(), input)),
                    Err(why) => troubles.push(why),
                }
            }
            None => {}
        }
        troubles
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The keyboard's pipe ended.
    pub fn keyboard_closed(&mut self) {
        self.keyboard = None;
    }

    /// Sends to the chosen port. A keyboard does not get its own notes back.
    pub fn play(&mut self, port: &str, played: &Played) {
        let own = self.keyboard.as_ref().is_some_and(|(name, _)| name == port);
        if own && played.from_keyboard {
            return;
        }
        let Some(synth) = self.open.get_mut(port) else { return };
        synth.keys.follow(&played.message);
        if synth.output.send(&played.message).is_err() {
            // Opened again at the next look, or reported then.
            self.open.remove(port);
        }
    }
}

impl Drop for Synths {
    fn drop(&mut self) {
        for synth in self.open.values_mut() {
            for off in synth.keys.release(|_| true) {
                // Nobody is left to hear about an error.
                let _ = synth.output.send(&off);
            }
        }
    }
}
