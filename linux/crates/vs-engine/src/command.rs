use serde::{Deserialize, Serialize};
use std::fmt;
use vs_proto::{Mmc, Param, Strip, TrackStatus};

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
    /// `confirmed` is needed to record or to overwrite a locator.
    Transport {
        action: Mmc,
        #[serde(default)]
        confirmed: bool,
    },
    Meters {
        on: bool,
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
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotConnected => "The recorder is not connected.",
            Self::ValueUnknown => {
                "The recorder has not reported this value yet. Read the mixer first."
            }
            Self::OutOfRange => {
                "That strip has no such control, or the value is outside its range."
            }
            Self::NeedsConfirmation => {
                "This overwrites something on the recorder and needs to be confirmed."
            }
        })
    }
}

impl std::error::Error for Refusal {}
