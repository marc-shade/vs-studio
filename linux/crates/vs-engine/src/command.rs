use serde::{Deserialize, Serialize};
use std::fmt;
use vs_proto::{AudioRead, Edit, Mmc, Param, Routes, Strip, TrackStatus, Unit, UnitParam};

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
    /// Change audio or a name. [`Audio::edit`](crate::Audio::edit) shows what
    /// becomes of it.
    Edit {
        #[serde(flatten)]
        edit: Edit,
        #[serde(default)]
        confirmed: bool,
    },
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
            Self::Restoring => "The routing is being restored. Wait until that is done.",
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
