use crate::{PipelineDefinition, SessionProfile};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackInput {
    pub id: String,
    pub source_id: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub offset_us: u64,
    #[serde(default)]
    pub pipeline: Option<PipelineDefinition>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRequest {
    pub title: String,
    pub profile: SessionProfile,
    pub tracks: Vec<TrackInput>,
}
