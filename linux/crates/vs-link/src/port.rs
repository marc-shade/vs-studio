use crate::{LinkError, worker::Event};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::mpsc::Sender,
    thread,
};

const CLIENT: &str = "VS Studio";
const O_NONBLOCK: i32 = 0o4000;

/// Where the recorder is.
#[derive(Clone, Debug, Default)]
pub enum Target {
    /// Ask every MIDI port until a VS-1680 answers.
    #[default]
    Auto,
    /// The port whose name contains this text, in any letter case.
    Named(String),
    /// Two named pipes, for the recorder model.
    Pipes { rx: PathBuf, tx: PathBuf },
}

/// A MIDI interface that can both send and receive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// Changes every time the interface is plugged in.
    id: String,
    pub name: String,
}

/// ALSA names look like `UM-ONE:UM-ONE MIDI 1 24:0`.
fn readable(name: &str) -> String {
    let name = match name.rsplit_once(' ') {
        Some((name, address)) if address.contains(':') => name,
        _ => name,
    };
    name.split_once(':').map_or(name, |(_, port)| port).into()
}

/// MIDI interfaces present now, without ALSA's loopback port and our own.
pub fn ports() -> Result<Vec<PortInfo>, LinkError> {
    let error = |e: midir::InitError| LinkError::Midi(e.to_string());
    let input = MidiInput::new("VS Studio scan").map_err(error)?;
    let output = MidiOutput::new("VS Studio scan").map_err(error)?;
    let receiving: Vec<_> = input.ports().iter().map(|p| p.id()).collect();
    Ok(output
        .ports()
        .iter()
        .filter_map(|p| {
            Some(PortInfo {
                id: p.id(),
                name: output.port_name(p).ok()?,
            })
        })
        .filter(|p| receiving.contains(&p.id))
        .filter(|p| !p.name.starts_with("Midi Through") && !p.name.starts_with(CLIENT))
        .map(|p| PortInfo {
            name: readable(&p.name),
            ..p
        })
        .collect())
}

impl Target {
    pub(crate) fn matching(&self, ports: Vec<PortInfo>) -> Vec<PortInfo> {
        match self {
            Self::Named(wanted) => {
                let wanted = wanted.to_lowercase();
                ports
                    .into_iter()
                    .filter(|p| p.name.to_lowercase().contains(&wanted))
                    .collect()
            }
            _ => ports,
        }
    }
}

/// An open connection. Received bytes go to the channel as [`Event::Bytes`]
/// with `generation`, so leftovers of a closed port can be told apart.
pub(crate) enum Port {
    Midi {
        info: PortInfo,
        output: MidiOutputConnection,
        _input: MidiInputConnection<()>,
    },
    Pipes {
        output: File,
    },
}

impl Port {
    pub fn open(info: PortInfo, generation: u64, events: Sender<Event>) -> Result<Self, String> {
        let gone = || "The MIDI interface was unplugged.".to_string();
        let busy = |e: &dyn std::fmt::Display| format!("{} cannot be opened: {e}.", info.name);
        let mut input = MidiInput::new(CLIENT).map_err(|e| busy(&e))?;
        input.ignore(Ignore::None);
        let output = MidiOutput::new(CLIENT).map_err(|e| busy(&e))?;
        let from = input.find_port_by_id(&info.id).ok_or_else(gone)?;
        let to = output.find_port_by_id(&info.id).ok_or_else(gone)?;
        let output = output.connect(&to, "to recorder").map_err(|e| busy(&e))?;
        let receive = move |_: u64, bytes: &[u8], _: &mut ()| {
            // The worker is gone only while the program is closing.
            let _ = events.send(Event::Bytes(generation, bytes.to_vec()));
        };
        let _input = input
            .connect(&from, "from recorder", receive, ())
            .map_err(|e| busy(&e))?;
        Ok(Self::Midi {
            info,
            output,
            _input,
        })
    }

    pub fn open_pipes(
        rx: &PathBuf,
        tx: &PathBuf,
        generation: u64,
        events: Sender<Event>,
    ) -> io::Result<Self> {
        // Fails at once when nothing listens, instead of waiting for it.
        let output = OpenOptions::new()
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open(tx)?;
        let mut input = File::open(rx)?;
        thread::Builder::new()
            .name("vs-pipe".into())
            .spawn(move || {
                let mut buffer = [0; 4096];
                loop {
                    let event = match input.read(&mut buffer) {
                        Ok(0) => Event::Closed(generation, "The recorder model ended.".into()),
                        Ok(n) => Event::Bytes(generation, buffer[..n].to_vec()),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => Event::Closed(generation, e.to_string()),
                    };
                    let last = matches!(event, Event::Closed(..));
                    if events.send(event).is_err() || last {
                        return;
                    }
                }
            })?;
        Ok(Self::Pipes { output })
    }

    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        match self {
            Self::Midi { output, .. } => output.send(message).map_err(|e| e.to_string()),
            Self::Pipes { output } => output.write_all(message).map_err(|e| e.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Midi { info, .. } => &info.name,
            Self::Pipes { .. } => "recorder model",
        }
    }

    /// False once the interface is no longer plugged in.
    pub fn present(&self, ports: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => ports.iter().any(|p| p.id == info.id),
            Self::Pipes { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_their_alsa_addresses() {
        assert_eq!(readable("UM-ONE:UM-ONE MIDI 1 24:0"), "UM-ONE MIDI 1");
        assert_eq!(readable("plain"), "plain");
        assert_eq!(readable("two words"), "two words");
    }

    #[test]
    fn named_targets_ignore_letter_case() {
        let port = |name: &str| PortInfo {
            id: name.into(),
            name: name.into(),
        };
        let found =
            Target::Named("um-one".into()).matching(vec![port("UM-ONE MIDI 1"), port("Juno")]);
        assert_eq!(found, [port("UM-ONE MIDI 1")]);
    }
}
