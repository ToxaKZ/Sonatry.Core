use crate::PipelineDefinition;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProfile {
    pub id: String,
    pub recognizer_id: String,
    #[serde(default = "segmenter")]
    pub segmenter_id: String,
    #[serde(default = "language")]
    pub language: String,
    #[serde(default = "chunk")]
    pub chunk_seconds: u32,
    #[serde(default = "capacity")]
    pub audio_queue_capacity: usize,
    #[serde(default)]
    pub pipeline: Option<PipelineDefinition>,
}
fn segmenter() -> String {
    "fixed".into()
}
fn language() -> String {
    "auto".into()
}
fn chunk() -> u32 {
    5
}
fn capacity() -> usize {
    4
}
