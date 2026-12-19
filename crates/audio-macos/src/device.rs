use serde::{Deserialize, Serialize};

/// A connected input/output selected by its stable CoreAudio device UID.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}
