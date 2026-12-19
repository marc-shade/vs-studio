use crate::{Command, Song, Surface};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::BTreeMap,
    ops::{Index, IndexMut},
    sync::Arc,
};
use vs_proto::{
    Edit, Identity, Param, Position, Routes, STRIPS, Setup, Strip, SyncGen, Timecode, TrackStatus, Unit,
    UnitParam, VTrack,
};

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
pub enum Value<T = u8> {
    #[default]
    Unknown,
    /// Sent by us, or reported earlier, and not confirmed since.
    Sent(T),
    Reported(T),
}

impl<T: Copy> Value<T> {
    /// The same knowledge about a value written differently.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Value<U> {
        match self {
            Self::Unknown => Value::Unknown,
            Self::Sent(v) => Value::Sent(f(v)),
            Self::Reported(v) => Value::Reported(f(v)),
        }
    }

    pub const fn get(self) -> Option<T> {
        match self {
            Self::Unknown => None,
            Self::Sent(v) | Self::Reported(v) => Some(v),
        }
    }

    /// The same value, no longer confirmed.
    pub(crate) fn in_doubt(self) -> Self {
        match self {
            Self::Unknown => Self::Unknown,
            Self::Sent(v) | Self::Reported(v) => Self::Sent(v),
        }
    }
}

/// One effect unit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectState {
    /// Its algorithm's number, once it is read. See [`vs_proto::Algorithm`].
    pub algorithm: Option<u16>,
    /// The recorder's name for what is loaded.
    pub name: String,
    /// The unit does not answer. Its effect board can be missing, and some
    /// algorithms of the unit before it need both.
    pub silent: bool,
    /// The algorithm's fields, in its order.
    pub values: Vec<Value<i16>>,
    pub return_level: Value,
    /// Its insert in the master.
    pub insert: Value,
    pub insert_send: Value,
    pub insert_return: Value,
}

impl Index<UnitParam> for EffectState {
    type Output = Value;
    fn index(&self, param: UnitParam) -> &Value {
        match param {
            UnitParam::Return => &self.return_level,
            UnitParam::Insert => &self.insert,
            UnitParam::InsertSend => &self.insert_send,
            UnitParam::InsertReturn => &self.insert_return,
        }
    }
}

impl IndexMut<UnitParam> for EffectState {
    fn index_mut(&mut self, param: UnitParam) -> &mut Value {
        match param {
            UnitParam::Return => &mut self.return_level,
            UnitParam::Insert => &mut self.insert,
            UnitParam::InsertSend => &mut self.insert_send,
            UnitParam::InsertReturn => &mut self.insert_return,
        }
    }
}

/// What was read about the audio on V-Tracks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    pub names: BTreeMap<VTrack, String>,
    /// How many pieces of recorded audio a V-Track has.
    pub events: BTreeMap<VTrack, u32>,
    pub wave: Option<Wave>,
    /// The last edit, with its result.
    pub edit: Option<EditState>,
    /// How often the recorder may have recorded since the program began.
    /// What was read of the audio before the last time is old.
    #[serde(default)]
    pub recordings: u64,
    /// How many edits that move audio were sent. The same holds after each.
    #[serde(default)]
    pub moved: u64,
}

/// A waveform, as far as it has arrived.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wave {
    /// Number of the command that asked for it.
    pub number: u64,
    pub take: VTrack,
    pub start: u32,
    /// Blocks for each point.
    pub step: u16,
    /// How many points were asked for.
    pub wanted: u16,
    /// Peaks, up to [`FULL_SCALE`](vs_proto::FULL_SCALE), 1 dB each. 0 is silence.
    pub points: Vec<u8>,
    /// The rest will not come.
    pub failed: bool,
}

/// A change that the recorder is asked to confirm by reading it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// Number of the command that asked for it.
    pub number: u64,
    pub kind: TaskKind,
    pub status: TaskStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Sync(SyncGen),
    /// The new title.
    Rename(String),
    /// Levels and pans of the 16 tracks.
    Mix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Running,
    Confirmed,
    /// The recorder has something else than was sent.
    Different,
    /// Nothing was sent: the title was another one by then, or the recorder was started.
    NotSent,
    /// It may have been made or not.
    Unanswered,
}

impl Task {
    /// Whether its result is still to come.
    pub const fn is_open(&self) -> bool {
        matches!(self.status, TaskStatus::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EditState {
    /// Number of the command that asked for it.
    pub number: u64,
    pub edit: Edit,
    pub status: EditStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditStatus {
    /// Until the recorder shows once more that it stands still.
    Waiting,
    Sent,
    Confirmed,
    /// The recorder's error number.
    Refused(u8),
    /// It may have been made or not.
    Unanswered,
    /// The transport was started, or the recorder went away.
    NotSent,
}

impl EditState {
    /// Whether its result is still to come.
    pub const fn is_open(&self) -> bool {
        matches!(self.status, EditStatus::Waiting | EditStatus::Sent)
    }
}

impl std::fmt::Display for EditState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            EditStatus::Waiting => f.write_str("Checking that the recorder stands still."),
            EditStatus::Sent => f.write_str("Waiting for the recorder."),
            EditStatus::Confirmed => f.write_str("The recorder confirmed the edit."),
            EditStatus::Refused(code) => {
                write!(f, "{} Nothing was changed.", crate::engine::audio::error_text(code))
            }
            EditStatus::Unanswered => f.write_str(
                "The recorder did not confirm the edit. Look at it on the recorder before you go on.",
            ),
            EditStatus::NotSent => f.write_str("The recorder did not stand still. Nothing was changed."),
        }
    }
}

/// Every setting of one strip: `strip[Param::Level]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripState {
    values: [Value; Param::COUNT],
    /// Meter code 0 to 54. See [`vs_proto::meter_db`].
    pub meter: Option<u8>,
}

impl Default for StripState {
    fn default() -> Self {
        Self { values: [Value::Unknown; Param::COUNT], meter: None }
    }
}

impl Index<Param> for StripState {
    type Output = Value;
    fn index(&self, param: Param) -> &Value {
        &self.values[param.index()]
    }
}

impl IndexMut<Param> for StripState {
    fn index_mut(&mut self, param: Param) -> &mut Value {
        &mut self.values[param.index()]
    }
}

/// As text a strip lists its known values by name.
#[derive(Serialize, Deserialize)]
struct StripText {
    #[serde(flatten)]
    values: BTreeMap<Param, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meter: Option<u8>,
}

impl Serialize for StripState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let known = Param::ALL.into_iter().filter(|p| self[*p] != Value::Unknown);
        StripText { values: known.map(|p| (p, self[p])).collect(), meter: self.meter }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StripState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = StripText::deserialize(deserializer)?;
        let mut strip = Self { meter: text.meter, ..Self::default() };
        for (param, value) in text.values {
            strip[param] = value;
        }
        Ok(strip)
    }
}

impl StripState {
    pub fn track_status(&self) -> Option<TrackStatus> {
        self[Param::Status].get().and_then(TrackStatus::from_register)
    }

    /// Whether this strip is muted. A track can be in two places, and is known
    /// no better than the one that is known less.
    pub fn muted(&self, strip: Strip) -> Value<bool> {
        let channel = self[Param::Mute].map(|v| v != 0);
        let status = match strip {
            Strip::Track(_) => {
                self[Param::Status].map(|v| TrackStatus::from_register(v) == Some(TrackStatus::Mute))
            }
            Strip::Input(_) => return channel,
        };
        match (channel, status) {
            (Value::Reported(a), Value::Reported(b)) => Value::Reported(a || b),
            (a, b) => a.get().zip(b.get()).map_or(Value::Unknown, |(a, b)| Value::Sent(a || b)),
        }
    }

    /// What its mute button does. Unmuting a track clears both places.
    pub fn press_mute(&self, strip: Strip) -> Vec<Command> {
        let Some(muted) = self.muted(strip).get() else { return Vec::new() };
        let mute = |value| Command::Set { strip, param: Param::Mute, value };
        match strip {
            Strip::Input(_) => vec![mute(u8::from(!muted))],
            Strip::Track(track) if !muted => vec![Command::Track { track, status: TrackStatus::Mute }],
            Strip::Track(track) => {
                let channel = self[Param::Mute].get() != Some(0);
                let status = self.track_status() == Some(TrackStatus::Mute);
                let play = Command::Track { track, status: TrackStatus::Play };
                channel.then(|| mute(0)).into_iter().chain(status.then_some(play)).collect()
            }
        }
    }

    /// What a track's arm button does. Only arming: nothing is recorded by it.
    pub fn press_arm(&self, track: u8) -> Vec<Command> {
        let status = match self.track_status() {
            None => return Vec::new(),
            Some(TrackStatus::Arm) => TrackStatus::Play,
            Some(_) => TrackStatus::Arm,
        };
        vec![Command::Track { track, status }]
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

/// What moves the song on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clock {
    #[default]
    Internal,
    /// The recorder's MIDI clock.
    Recorder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Playback {
    #[default]
    Stopped,
    /// For the recorder's clock to start.
    Waiting,
    Playing,
}

/// The sequencer and its song.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// As text only its size. The notes are long and change seldom.
    #[serde(with = "outline")]
    pub song: Arc<Song>,
    /// Another number for every change of the song.
    pub revision: u64,
    /// The file's name.
    pub name: Option<String>,
    pub unsaved: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub playback: Playback,
    /// In ticks.
    pub position: u32,
    pub looping: bool,
    /// Keyboard and mixer moves are put into the song while it plays.
    pub capture: bool,
    pub clock: Clock,
    /// Controllers in the song that the recorder knows move its mixer. Off for
    /// files of other programs, where they are meant for synthesizers.
    pub moves: bool,
    pub notice: String,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            song: Arc::default(),
            revision: 0,
            name: None,
            unsaved: false,
            can_undo: false,
            can_redo: false,
            playback: Playback::Stopped,
            position: 0,
            looping: false,
            capture: false,
            clock: Clock::Internal,
            moves: true,
            notice: String::new(),
        }
    }
}

mod outline {
    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Outline {
        bars: u16,
        bpm: u16,
        events: usize,
    }

    pub fn serialize<S: Serializer>(song: &Arc<Song>, serializer: S) -> Result<S::Ok, S::Error> {
        Outline { bars: song.bars(), bpm: song.bpm(), events: song.events().len() }.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<Song>, D::Error> {
        let Outline { bars, bpm, .. } = Outline::deserialize(deserializer)?;
        Song::empty(bars, bpm).map(Arc::new).ok_or_else(|| serde::de::Error::custom("not a song"))
    }
}

/// MIDI ports beside the recorder's, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ports {
    /// The chosen keyboard. Without one, notes are taken from the recorder's port.
    pub keyboard: Option<String>,
    /// The port of each channel's synthesizer.
    pub synths: [Option<String>; 16],
    /// The mixer whose controls move the recorder's. See [`Surface`].
    #[serde(default)]
    pub surface: Option<String>,
    /// The port that the recorder is asked on now.
    #[serde(default)]
    pub recorder: Option<String>,
    /// What is plugged in now.
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// What cannot be used, one sentence each.
    pub troubles: Vec<String>,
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
    /// While the routing is restored: how many of the [`Row::COUNT`] rows the
    /// recorder confirmed. When it ends, [`routes`](Self::routes) tells the result.
    ///
    /// [`Row::COUNT`]: vs_proto::Row::COUNT
    #[serde(default)]
    pub restoring: Option<u8>,
    /// Commands accepted so far. A command's own number is its answer.
    pub commands: u64,
    /// Counts how often all values were forgotten, for another song or recorder.
    pub epoch: u64,
    /// From MTC, when the recorder sends it.
    pub timecode: Option<Timecode>,
    /// From position requests, when it does not.
    pub position: Option<Position>,
    /// The recorder gives no position while it plays. `position` is then
    /// counted on by the computer from the last one the recorder gave.
    pub position_counted: bool,
    pub meters_on: Value,
    pub strips: [StripState; STRIPS],
    /// 0 when the EQ of all strips has 2 bands, 1 when it has 3.
    #[serde(default)]
    pub eq_mode: Value,
    #[serde(default)]
    pub effects: [EffectState; 4],
    #[serde(default)]
    pub audio: Audio,
    #[serde(default)]
    pub session: Session,
    #[serde(default)]
    pub ports: Ports,
    #[serde(default)]
    pub surface: Surface,
    /// The recorder's MIDI settings in the order of [`Setup::ALL`], after
    /// [`Command::ReadSetup`](crate::Command::ReadSetup).
    #[serde(default)]
    pub setup: [Value; 7],
    /// How many songs the recorder's disk has, after [`Command::ReadSong`](crate::Command::ReadSong).
    #[serde(default)]
    pub songs: Option<u16>,
    /// The last change of the sync generator, the title or the mix, with its result.
    #[serde(default)]
    pub task: Option<Task>,
    /// One sentence for the status line.
    pub notice: String,
}

impl State {
    pub fn strip(&self, strip: Strip) -> &StripState {
        &self.strips[strip.index()]
    }

    /// The strip that has the EQ and sends of this one: itself, or the one
    /// before it in a linked pair. None while the link is not known.
    pub fn leader(&self, strip: Strip) -> Option<Strip> {
        let odd = match strip {
            Strip::Track(n) => Strip::Track(n & !1),
            Strip::Input(n) => Strip::Input(n & !1),
        };
        let linked = self.strip(strip)[Param::Link].get()?;
        Some(if linked == 0 { strip } else { odd })
    }

    pub fn setup(&self, field: Setup) -> Value {
        self.setup[field as usize]
    }

    pub fn effect(&self, unit: Unit) -> &EffectState {
        &self.effects[unit as usize]
    }

    /// Stop has to work even while the recorder does not answer.
    pub fn takes_stop(&self) -> bool {
        self.link == Link::Online || self.link != Link::Lost && self.device_known
    }

    /// Every routing switch, once the recorder has reported them all. None
    /// while they are being replaced.
    pub fn routes(&self) -> Option<Routes> {
        if self.restoring.is_some() {
            return None;
        }
        Routes::read(|strip, param| match self.strip(strip)[param] {
            Value::Reported(v) => Some(v == 1),
            _ => None,
        })
    }

    /// The recorder itself showed that it stands still, and it is not set to record.
    pub fn at_rest(&self) -> bool {
        self.motion == Motion::Stopped && self.motion_reported && !self.record.is_on()
    }

    /// Tracks known to be armed. Bit 0 is track 1.
    pub fn armed(&self) -> u16 {
        let armed = |i: &usize| self.strips[*i].track_status() == Some(TrackStatus::Arm);
        (0..16).filter(armed).fold(0, |mask, i| mask | 1 << i)
    }
}
