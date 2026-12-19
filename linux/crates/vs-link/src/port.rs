use crate::{LinkError, worker::Event};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{FileTypeExt, OpenOptionsExt},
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
    /// Without a number.
    plain: String,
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

/// MIDI interfaces present now that can send and receive, without ALSA's
/// loopback port and our own.
pub fn ports() -> Result<Vec<PortInfo>, LinkError> {
    scan().map(|found| found.both())
}

/// Everything that is plugged in.
pub(crate) struct Found {
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
}

impl Found {
    pub fn both(&self) -> Vec<PortInfo> {
        self.outputs.iter().filter(|o| self.inputs.iter().any(|i| i.id == o.id)).cloned().collect()
    }
}

/// Equal names get numbers, so that each can be chosen.
fn listed(ports: impl Iterator<Item = (String, String)>) -> Vec<PortInfo> {
    let mut list: Vec<PortInfo> = Vec::new();
    for (id, name) in ports {
        if name.starts_with("Midi Through") || name.starts_with(CLIENT) {
            continue;
        }
        let name = readable(&name);
        let same = list.iter().filter(|p| p.plain == name).count();
        let shown = if same == 0 { name.clone() } else { format!("{name} ({})", same + 1) };
        list.push(PortInfo { id, plain: name, name: shown });
    }
    list
}

pub(crate) fn scan() -> Result<Found, LinkError> {
    let error = |e: midir::InitError| LinkError::Midi(e.to_string());
    let input = MidiInput::new("VS Studio scan").map_err(error)?;
    let output = MidiOutput::new("VS Studio scan").map_err(error)?;
    // A port without a name went away just now.
    let (inputs, outputs) = (input.ports(), output.ports());
    Ok(Found {
        inputs: listed(inputs.iter().filter_map(|p| Some((p.id(), input.port_name(p).ok()?)))),
        outputs: listed(outputs.iter().filter_map(|p| Some((p.id(), output.port_name(p).ok()?)))),
    })
}

impl Target {
    pub(crate) fn matching(&self, ports: Vec<PortInfo>) -> Vec<PortInfo> {
        match self {
            Self::Named(wanted) => {
                let wanted = wanted.to_lowercase();
                ports.into_iter().filter(|p| p.name.to_lowercase().contains(&wanted)).collect()
            }
            _ => ports,
        }
    }
}

/// An open connection. Received bytes go to the channel as [`Event::Bytes`]
/// with `generation`, so leftovers of a closed port can be told apart.
pub(crate) enum Port {
    Midi { info: PortInfo, output: MidiOutputConnection, _input: MidiInputConnection<()> },
    Pipes { output: File },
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
        let _input = input.connect(&from, "from recorder", receive, ()).map_err(|e| busy(&e))?;
        Ok(Self::Midi { info, output, _input })
    }

    pub fn open_pipes(
        rx: &PathBuf,
        tx: &PathBuf,
        generation: u64,
        events: Sender<Event>,
    ) -> io::Result<Self> {
        // Fails at once when nothing listens, instead of waiting for it.
        let output = OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(tx)?;
        let mut input = File::open(rx)?;
        thread::Builder::new().name("vs-pipe".into()).spawn(move || {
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

fn missing(name: &str) -> String {
    format!("{name} is not plugged in.")
}

/// A synthesizer's port, or a raw MIDI device or pipe when the name is a path.
pub(crate) enum Output {
    Midi { info: PortInfo, connection: MidiOutputConnection },
    File(File),
}

impl Output {
    pub fn open(name: &str, present: &[PortInfo]) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{name} cannot be opened: {e}.");
        if name.starts_with('/') {
            let file = OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(name);
            return file.map(Self::File).map_err(|e| failed(&e));
        }
        let info = present.iter().find(|p| p.name == name).ok_or_else(|| missing(name))?;
        let output = MidiOutput::new(CLIENT).map_err(|e| failed(&e))?;
        let to = output.find_port_by_id(&info.id).ok_or_else(|| missing(name))?;
        let connection = output.connect(&to, "to synthesizer").map_err(|e| failed(&e))?;
        Ok(Self::Midi { info: info.clone(), connection })
    }

    pub fn is_present(&self, present: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => present.contains(info),
            Self::File(_) => true,
        }
    }

    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        match self {
            Self::Midi { connection, .. } => connection.send(message).map_err(|e| e.to_string()),
            Self::File(file) => file.write_all(message).map_err(|e| e.to_string()),
        }
    }
}

/// A keyboard's port. Its bytes arrive as [`Event::Keys`].
pub(crate) enum Input {
    Midi {
        info: PortInfo,
        _connection: MidiInputConnection<()>,
    },
    /// Read by a thread that ends with the file or the program.
    File,
}

impl Input {
    pub fn open(
        name: &str,
        present: &[PortInfo],
        generation: u64,
        events: Sender<Event>,
    ) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{name} cannot be opened: {e}.");
        if name.starts_with('/') {
            // Reading a pipe that we could also write to waits for bytes, also
            // while no other program has it open.
            let pipe = std::fs::metadata(name).is_ok_and(|m| m.file_type().is_fifo());
            let mut file = OpenOptions::new().read(true).write(pipe).open(name).map_err(|e| failed(&e))?;
            thread::Builder::new()
                .name("vs-keys".into())
                .spawn(move || {
                    let mut buffer = [0; 256];
                    loop {
                        let event = match file.read(&mut buffer) {
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Ok(n) if n > 0 => Event::Keys(generation, buffer[..n].to_vec()),
                            _ => Event::KeyboardClosed(generation),
                        };
                        let last = matches!(event, Event::KeyboardClosed(_));
                        if events.send(event).is_err() || last {
                            return;
                        }
                    }
                })
                .map_err(|e| failed(&e))?;
            return Ok(Self::File);
        }
        let info = present.iter().find(|p| p.name == name).ok_or_else(|| missing(name))?;
        let input = MidiInput::new(CLIENT).map_err(|e| failed(&e))?;
        let from = input.find_port_by_id(&info.id).ok_or_else(|| missing(name))?;
        let receive = move |_: u64, bytes: &[u8], _: &mut ()| {
            // The worker is gone only while the program is closing.
            let _ = events.send(Event::Keys(generation, bytes.to_vec()));
        };
        let connection = input.connect(&from, "from keyboard", receive, ()).map_err(|e| failed(&e))?;
        Ok(Self::Midi { info: info.clone(), _connection: connection })
    }

    pub fn is_present(&self, present: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => present.contains(info),
            Self::File => true,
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
        let port = |name: &str| PortInfo { id: name.into(), plain: name.into(), name: name.into() };
        let found = Target::Named("um-one".into()).matching(vec![port("UM-ONE MIDI 1"), port("Juno")]);
        assert_eq!(found, [port("UM-ONE MIDI 1")]);
    }

    #[test]
    fn two_ports_of_one_name_can_be_told_apart() {
        let ports = [("a", "X:Synth 20:0"), ("b", "Midi Through:Port 14:0"), ("c", "X:Synth 24:0")];
        let ports = listed(ports.into_iter().map(|(id, name)| (id.into(), name.into())));
        let names: Vec<_> = ports.iter().map(|p| (&p.id[..], &p.name[..])).collect();
        assert_eq!(names, [("a", "Synth"), ("c", "Synth (2)")]);
    }
}
