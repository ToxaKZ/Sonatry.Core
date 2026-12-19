//! Bounded fixed-window segmentation with explicit tail flushing.
use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;

pub struct FixedFactory;
impl ModuleFactory for FixedFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "fixed".into(),
            kind: "speechSegmenter".into(),
            description: "Fixed windows; duration comes from the session profile.".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            parameters: json!({"type":"object"}),
            external_input: false,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(FixedSegmenter))
    }
}
struct FixedSegmenter;
#[async_trait]
impl Module for FixedSegmenter {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let size = context.profile.chunk_seconds as usize * 16000;
        let mut buffer = Vec::with_capacity(size);
        let mut start = 0;
        let mut expected = None;
        while let Some(payload) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Segmentation requires audio frames.",
                ));
            };
            if frame.sample_rate != 16000 || frame.channels != 1 {
                return Err(CoreError::new(
                    "unsupported_audio",
                    "Fixed segmentation currently requires 16 kHz mono input.",
                ));
            }
            if expected.is_some_and(|position| position != frame.start_sample) {
                return Err(CoreError::new(
                    "audio_discontinuity",
                    "An audio gap was detected before segmentation.",
                ));
            }
            if buffer.is_empty() {
                start = frame.start_sample;
            }
            expected = Some(frame.start_sample + frame.samples.len() as u64);
            let mut offset = 0;
            while offset < frame.samples.len() {
                let take = (size - buffer.len()).min(frame.samples.len() - offset);
                buffer.extend_from_slice(&frame.samples[offset..offset + take]);
                offset += take;
                if buffer.len() == size {
                    let samples = std::mem::replace(&mut buffer, Vec::with_capacity(size));
                    emit(&context, start, samples).await?;
                    start += size as u64;
                }
            }
        }
        if !buffer.is_empty() {
            emit(&context, start, buffer).await?;
        }
        Ok(())
    }
}
async fn emit(context: &ModuleContext, start: u64, samples: Vec<f32>) -> CoreResult<()> {
    let segment = SpeechSegment::from_samples(&context.track, start, samples)?;
    context
        .send("speech.segment", Payload::Speech(segment))
        .await
}
