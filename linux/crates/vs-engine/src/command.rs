use serde::{Deserialize, Serialize};
use std::fmt;
use vs_proto::{Mmc, Param, Routes, Strip, TrackStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotConnected => "The recorder is not connected.",
            Self::ValueUnknown => "The recorder has not reported this value yet. Read the mixer first.",
            Self::OutOfRange => "That strip has no such control, or the value is outside its range.",
            Self::NotStopped => "Stop the recorder first. This changes only while it stands still.",
            Self::Restoring => "The routing is being restored. Wait until that is done.",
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
