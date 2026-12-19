use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum CaptureMessage {
    Ready {
        #[serde(rename = "sampleRate")]
        sample_rate: u32,
        channels: u16,
    },
    Frame {
        #[serde(rename = "trackId")]
        track_id: String,
        sequence: u64,
        #[serde(rename = "positionSamples")]
        position_samples: u64,
        samples: String,
    },
    Error {
        code: String,
        message: String,
    },
}
