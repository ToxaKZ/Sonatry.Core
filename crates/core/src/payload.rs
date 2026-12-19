use serde::{Deserialize, Serialize};
use serde_json::Value;
use sonatry_types::{
    CoreError, CoreResult, MAX_REVISION, MAX_TIME_US, TrackInput, TranscriptSegment,
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFrame {
    pub start_sample: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Arc<Vec<f32>>,
}

#[derive(Clone, Debug)]
pub struct SpeechSegment {
    pub id: Uuid,
    pub track_id: String,
    pub start_us: u64,
    pub end_us: u64,
    pub sample_rate: u32,
    pub samples: Arc<Vec<f32>>,
}

#[derive(Clone, Debug)]
pub enum Payload {
    Audio(AudioFrame),
    Speech(SpeechSegment),
    Transcript(TranscriptSegment),
    Json(Value),
}

impl Payload {
    pub fn validate(&self) -> CoreResult<()> {
        let invalid = match self {
            Self::Audio(frame) => {
                frame.samples.is_empty()
                    || frame.samples.len() > 2_097_152
                    || !(1..=8).contains(&frame.channels)
                    || !(1..=384_000).contains(&frame.sample_rate)
                    || !frame.samples.len().is_multiple_of(frame.channels as usize)
                    || frame.samples.iter().any(|v| !v.is_finite())
                    || frame
                        .start_sample
                        .checked_add((frame.samples.len() / frame.channels.max(1) as usize) as u64)
                        .is_none()
            }
            Self::Speech(segment) => {
                segment.samples.is_empty()
                    || segment.samples.len() > 480_000
                    || segment.sample_rate != 16000
                    || segment.samples.iter().any(|v| !v.is_finite())
                    || segment.end_us <= segment.start_us
                    || segment.end_us > MAX_TIME_US
            }
            Self::Transcript(segment) => {
                segment.end_us <= segment.start_us
                    || segment.end_us > MAX_TIME_US
                    || segment.revision == 0
                    || segment.revision > MAX_REVISION
                    || segment.text.len() > 1_048_576
            }
            Self::Json(value) => value.to_string().len() > 1_048_576,
        };
        if invalid {
            Err(CoreError::new(
                "invalid_payload",
                "The module emitted an invalid or oversized payload.",
            ))
        } else {
            Ok(())
        }
    }
    pub fn schema(&self) -> &str {
        match self {
            Self::Audio(_) => "audio.frame.v1",
            Self::Speech(_) => "speech.segment.v1",
            Self::Transcript(_) => "transcript.segment.v1",
            Self::Json(_) => "json.v1",
        }
    }
}

impl SpeechSegment {
    /// Builds canonical 16 kHz mono speech with checked absolute microsecond positions.
    pub fn from_samples(track: &TrackInput, start: u64, samples: Vec<f32>) -> CoreResult<Self> {
        let position = |sample: u128| -> CoreResult<u64> {
            let time = sample * 1_000_000 / 16000 + u128::from(track.offset_us);
            if time > u128::from(MAX_TIME_US) {
                return Err(CoreError::new(
                    "invalid_audio",
                    "Audio time exceeds the supported range.",
                ));
            }
            Ok(time as u64)
        };
        if samples.is_empty() || samples.len() > 480_000 || samples.iter().any(|v| !v.is_finite()) {
            return Err(CoreError::new(
                "invalid_audio",
                "Speech requires 1–480000 finite mono samples.",
            ));
        }
        Ok(Self {
            id: Uuid::new_v4(),
            track_id: track.id.clone(),
            start_us: position(u128::from(start))?,
            end_us: position(u128::from(start) + samples.len() as u128)?,
            sample_rate: 16000,
            samples: Arc::new(samples),
        })
    }
}
