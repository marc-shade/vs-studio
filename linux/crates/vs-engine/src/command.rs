use crate::{Clip, Clock, Note, Song};
use serde::{Deserialize, Serialize};
use std::fmt;
use vs_proto::{AudioRead, Edit, Mix, Mmc, Param, Routes, Strip, SyncGen, TrackStatus, Unit, UnitParam};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Look for the recorder again.
    Identify,
    /// Read every mixer value again.
    ReadMixer,
    Set {
        strip: Strip,
        param: Param,
        value: u8,
    },
    Track {
        track: u8,
        status: TrackStatus,
    },
    /// Read every track's status, to see what recording would overwrite.
    ReadTracks,
    /// Record on the armed tracks. `tracks` must be exactly those, bit 0 for
    /// track 1, so that nothing is overwritten that nobody agreed to.
    Record {
        tracks: u16,
    },
    /// `confirmed` is needed to overwrite a locator. Recording has its own command.
    Transport {
        action: Mmc,
        #[serde(default)]
        confirmed: bool,
    },
    Meters {
        on: bool,
    },
    /// Set every routing switch, checking each row before the next one.
    /// [`State::restoring`](crate::State::restoring) shows how far it is.
    RestoreRoutes {
        routes: Routes,
    },
    /// Change a field of an effect. The number is its place in the list of the
    /// algorithm, which has to be the one the unit runs.
    Effect {
        unit: Unit,
        algorithm: u8,
        field: u8,
        value: i16,
    },
    SetUnit {
        unit: Unit,
        param: UnitParam,
        value: u8,
    },
    /// Load an algorithm. The unit's fields start from its own values.
    Algorithm {
        unit: Unit,
        number: u8,
        #[serde(default)]
        confirmed: bool,
    },
    /// Load an effect patch, which replaces all of the unit's fields. See
    /// [`Unit::patch`] for the numbers.
    Patch {
        unit: Unit,
        number: u16,
        #[serde(default)]
        confirmed: bool,
    },
    /// Read a name, an event count or a waveform. A new waveform takes the
    /// place of the one before; it can have up to [`WAVE_POINTS`](crate::WAVE_POINTS).
    Audio(AudioRead),
    /// Needs no recorder.
    Song(SongCommand),
    /// Use this port's keyboard, by a name from [`Ports::inputs`](crate::Ports::inputs).
    Keyboard {
        port: Option<String>,
    },
    /// Let the mixer at this port, an Akai MIDImix, move the recorder's
    /// tracks. A name that is both in [`Ports::inputs`](crate::Ports::inputs)
    /// and in [`Ports::outputs`](crate::Ports::outputs); the second is for its lamps.
    Surface {
        port: Option<String>,
    },
    /// Send the song's notes of a channel, from 0, to this port, by a name from
    /// [`Ports::outputs`](crate::Ports::outputs). Without one they go to the recorder's port.
    Synth {
        channel: u8,
        port: Option<String>,
    },
    /// Change audio or a name. [`Audio::edit`](crate::Audio::edit) shows what
    /// becomes of it.
    Edit {
        #[serde(flatten)]
        edit: Edit,
        #[serde(default)]
        confirmed: bool,
    },
    /// Read the recorder's MIDI settings into [`State::setup`](crate::State::setup).
    ReadSetup,
    /// Read the song's title and how many songs the disk has.
    ReadSong,
    /// What the recorder sends for a sequencer to follow. Only while it stands
    /// still and after its settings were read. [`State::task`](crate::State::task)
    /// tells whether it took the change, as for the two commands below.
    Sync {
        generator: SyncGen,
        #[serde(default)]
        confirmed: bool,
    },
    /// Give the open song another title of up to 12 characters. `from` is the
    /// title it has; with another one on the recorder nothing is written.
    RenameSong {
        from: String,
        title: String,
        #[serde(default)]
        confirmed: bool,
    },
    /// Set levels and pans of the 16 tracks.
    RecallMix {
        mix: Mix,
        #[serde(default)]
        confirmed: bool,
    },
}

/// What can be done with the sequencer's song. `confirmed` is needed to lose
/// changes that were not saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum SongCommand {
    New {
        #[serde(default)]
        confirmed: bool,
    },
    /// `moves` is as in [`Session::moves`](crate::Session::moves).
    Open {
        name: Option<String>,
        song: Song,
        moves: bool,
        #[serde(default)]
        confirmed: bool,
    },
    /// The song with this [`revision`](crate::Session::revision) was written to a file.
    Saved {
        name: String,
        revision: u64,
    },
    Tempo {
        bpm: u16,
    },
    Bars {
        bars: u16,
    },
    Loop {
        on: bool,
    },
    Moves {
        on: bool,
    },
    Capture {
        on: bool,
    },
    Clock {
        source: Clock,
    },
    Locate {
        tick: u32,
    },
    /// Play without the recorder.
    Play,
    Stop,
    /// Take notes out and put others in, as one step.
    Notes {
        #[serde(default)]
        remove: Vec<Note>,
        #[serde(default)]
        add: Vec<Note>,
    },
    /// Into an empty bar.
    Paste {
        bar: u16,
        clip: Clip,
    },
    ClearBar {
        bar: u16,
    },
    Undo,
    Redo,
}

/// Why a command was not carried out. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    NotConnected,
    ValueUnknown,
    OutOfRange,
    NeedsConfirmation,
    NothingArmed,
    TracksUnchecked,
    NotStopped,
    Restoring,
    Editing,
    Linked,
    TwoBands,
    OnRecorder,
    OtherAlgorithm,
    OtherUnit,
    SongPlays,
    SongUnsaved,
    BarInUse,
    NoSuchNote,
    SongFull,
    NothingToUndo,
    Busy,
    SetupUnread,
    OtherSong,
    Recording,
    RecordersPort,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotConnected => "The recorder is not connected.",
            Self::ValueUnknown => "The recorder has not reported this value yet. Read the mixer first.",
            Self::OutOfRange => "There is no such control, or the value is outside its range.",
            Self::OtherAlgorithm => "The effect unit has another algorithm now.",
            Self::OtherUnit => "That algorithm runs only on effect units 1 and 3.",
            Self::NotStopped => "Stop the recorder first. This changes only while it stands still.",
            Self::Linked => "The strip is linked to the one before it, which has the EQ and sends of both.",
            Self::TwoBands => "The recorder's EQ is set to 2 bands. The middle band needs its 3-band mode.",
            Self::OnRecorder => "This can be changed only on the recorder itself.",
            Self::SongPlays => "Stop the song first.",
            Self::SongUnsaved => "The song has changes that are not saved. This would lose them.",
            Self::BarInUse => "That bar has notes or other events. Clear it first.",
            Self::NoSuchNote => "The song has no such note any more, or no room for another one.",
            Self::SongFull => "The song is full. Take something out first.",
            Self::NothingToUndo => "There is nothing to undo or redo.",
            Self::Restoring => "The routing is being restored. Wait until that is done.",
            Self::Busy => "The recorder is still asked to confirm the last change. Wait until that is done.",
            Self::SetupUnread => "Read the recorder's MIDI settings first.",
            Self::OtherSong => "The recorder shows another title than the one to replace. Read it again.",
            Self::RecordersPort => "The recorder is on that port. Choose another for the mixer.",
            Self::Recording => "The recorder is recording. Wait until it has stopped.",
            Self::Editing => "An edit is being made. Wait until that is done.",
            Self::NothingArmed => "No track is armed.",
            Self::TracksUnchecked => {
                "Nothing was recorded: the armed tracks were not read just now, or are not the ones you \
                 agreed to. Check the tracks and try again."
            }
            Self::NeedsConfirmation => "This overwrites something on the recorder and needs to be confirmed.",
        })
    }
}

impl std::error::Error for Refusal {}
