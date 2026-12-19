use serde::{Deserialize, Serialize};

/// Native permission state; system-audio access has no public preflight API.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePermission {
    pub state: String,
    pub can_request: bool,
    pub message: String,
}
