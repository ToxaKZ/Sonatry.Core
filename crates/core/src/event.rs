use serde::Serialize;
use serde_json::Value;
use sonatry_types::{CoreError, SessionProfile, TrackInput};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Created,
    Starting,
    Running,
    Stopping,
    Completed,
    Canceled,
    Failed,
}

impl SessionState {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Canceled | Self::Failed)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub id: Uuid,
    pub title: String,
    pub state: SessionState,
    pub profile: SessionProfile,
    pub tracks: Vec<TrackInput>,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub last_event_sequence: u64,
    pub segment_count: usize,
    pub failure: Option<CoreError>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    pub sequence: u64,
    pub session_id: Uuid,
    pub timestamp: String,
    pub r#type: String,
    pub payload: Value,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventBatch {
    pub events: Vec<SessionEvent>,
    pub last_sequence: u64,
    pub oldest_sequence: u64,
}
