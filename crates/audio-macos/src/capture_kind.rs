use serde::{Deserialize, Serialize};

/// The two sources supported by the native CoreAudio helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureKind {
    Microphone,
    System,
}

impl CaptureKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::System => "system",
        }
    }
    pub fn type_id(self) -> &'static str {
        match self {
            Self::Microphone => "macos-microphone",
            Self::System => "macos-system",
        }
    }
    pub(crate) fn from_type(id: &str) -> Option<Self> {
        match id {
            "macos-microphone" => Some(Self::Microphone),
            "macos-system" => Some(Self::System),
            _ => None,
        }
    }
}
