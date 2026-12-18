use serde::{Deserialize, Serialize};
use vs_proto::{Identity, Param, Position, STRIPS, Strip, Timecode, TrackStatus};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// No MIDI port.
    #[default]
    Lost,
    /// The port is open and the recorder has not answered yet.
    Connecting,
    Online,
    /// The port is open but the recorder stopped answering.
    Silent,
}

/// What is known about one recorder register.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    #[default]
    Unknown,
    /// Sent by us, or reported earlier, and not confirmed since.
    Sent(u8),
    Reported(u8),
}

impl Value {
    pub const fn get(self) -> Option<u8> {
        match self {
            Self::Unknown => None,
            Self::Sent(v) | Self::Reported(v) => Some(v),
        }
    }

    /// The same value, no longer confirmed.
    pub(crate) const fn in_doubt(self) -> Self {
        match self {
            Self::Unknown => Self::Unknown,
            Self::Sent(v) | Self::Reported(v) => Self::Sent(v),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StripState {
    pub level: Value,
    pub pan: Value,
    pub status: Value,
    pub mute: Value,
    pub solo: Value,
    pub phase: Value,
    pub fader_group: Value,
    /// Meter code 0 to 54. See [`vs_proto::meter_db`].
    pub meter: Option<u8>,
}

impl StripState {
    pub const fn get(&self, param: Param) -> Value {
        match param {
            Param::Level => self.level,
            Param::Pan => self.pan,
            Param::Status => self.status,
            Param::Mute => self.mute,
            Param::Solo => self.solo,
            Param::Phase => self.phase,
            Param::FaderGroup => self.fader_group,
        }
    }

    pub(crate) fn set(&mut self, param: Param, value: Value) {
        *match param {
            Param::Level => &mut self.level,
            Param::Pan => &mut self.pan,
            Param::Status => &mut self.status,
            Param::Mute => &mut self.mute,
            Param::Solo => &mut self.solo,
            Param::Phase => &mut self.phase,
            Param::FaderGroup => &mut self.fader_group,
        } = value;
    }

    pub fn track_status(&self) -> Option<TrackStatus> {
        self.status.get().and_then(TrackStatus::from_register)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    Unknown,
    Stopped,
    Playing,
    Shuttling,
}

/// The recorder cannot be asked whether it records, so this says what is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    #[default]
    Off,
    /// We sent the record command.
    Sent,
    /// The recorder said that its REC button was pressed.
    Pressed,
    /// We sent punch out, and the transport still runs.
    OutSent,
    /// We sent stop or a winding command, and the recorder did not show yet
    /// that it obeyed.
    StopSent,
}

impl Record {
    /// True while the recorder may be writing audio.
    pub const fn is_on(self) -> bool {
        matches!(self, Self::Sent | Self::Pressed | Self::StopSent)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub link: Link,
    pub device: u8,
    /// A VS-1680 answered with this device ID since the program started.
    pub device_known: bool,
    pub identity: Option<Identity>,
    pub song: Option<String>,
    pub motion: Motion,
    /// False after a transport command, until the recorder itself shows `motion`.
    pub motion_reported: bool,
    pub record: Record,
    /// Every track's status was read in the last seconds, after
    /// [`Command::ReadTracks`](crate::Command::ReadTracks). Recording needs this.
    pub tracks_checked: bool,
    /// The reads of [`Command::ReadMixer`](crate::Command::ReadMixer) are not done yet.
    pub reading: bool,
    /// Commands accepted so far. A command's own number is its answer.
    pub commands: u64,
    /// Counts how often all values were forgotten, for another song or recorder.
    pub epoch: u64,
    /// From MTC, when the recorder sends it.
    pub timecode: Option<Timecode>,
    /// From position requests, when it does not.
    pub position: Option<Position>,
    pub meters_on: Value,
    pub strips: [StripState; STRIPS],
    /// One sentence for the status line.
    pub notice: String,
}

impl State {
    pub fn strip(&self, strip: Strip) -> &StripState {
        &self.strips[strip.index()]
    }

    /// Stop has to work even while the recorder does not answer.
    pub fn takes_stop(&self) -> bool {
        self.link == Link::Online || self.link != Link::Lost && self.device_known
    }

    /// Tracks known to be armed. Bit 0 is track 1.
    pub fn armed(&self) -> u16 {
        let armed = |i: &usize| self.strips[*i].track_status() == Some(TrackStatus::Arm);
        (0..16).filter(armed).fold(0, |mask, i| mask | 1 << i)
    }
}
