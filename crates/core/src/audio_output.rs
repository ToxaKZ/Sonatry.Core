use crate::AudioFrame;

/// One frame from an explicitly selected named graph output. PCM is never included in JSON events.
#[derive(Clone, Debug)]
pub struct AudioOutput {
    pub name: String,
    pub node_id: String,
    pub track_id: String,
    pub frame: AudioFrame,
}
