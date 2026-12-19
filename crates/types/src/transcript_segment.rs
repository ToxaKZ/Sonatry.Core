use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSegment {
    pub segment_id: Uuid,
    pub session_id: Uuid,
    pub track_id: String,
    pub start_us: u64,
    pub end_us: u64,
    pub text: String,
    pub language: String,
    pub speaker_id: Option<String>,
    pub revision: u32,
    pub is_final: bool,
}
