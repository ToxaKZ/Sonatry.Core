//! WAV and externally supplied PCM source adapters.
use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;
use std::sync::Arc;

pub struct WavFactory;
impl ModuleFactory for WavFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "wav".into(),
            kind: "audioSource".into(),
            description: "PCM16 WAV, 16 kHz mono or stereo.".into(),
            consumes: vec![],
            produces: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            parameters: json!({"type":"object","properties":{"frameSamples":{"type":"integer","default":1600,"minimum":160,"maximum":16000}}}),
            external_input: false,
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let size = instance.integer("frameSamples", 1600)? as usize;
        if !(160..=16000).contains(&size) {
            return Err(CoreError::new(
                "invalid_configuration",
                "frameSamples requires 160–16000 samples.",
            ));
        }
        Ok(Box::new(WavSource {
            frame_samples: size,
        }))
    }
}
struct WavSource {
    frame_samples: usize,
}
#[async_trait]
impl Module for WavSource {
    async fn run(self: Box<Self>, context: ModuleContext) -> CoreResult<()> {
        let mut reader = hound::WavReader::open(&context.track.location)
            .map_err(|_| CoreError::new("invalid_wav", "Cannot open the WAV input."))?;
        let spec = reader.spec();
        if spec.sample_rate != 16000
            || !(1..=2).contains(&spec.channels)
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err(CoreError::new(
                "unsupported_audio",
                "WAV input requires PCM16, 16 kHz, mono or stereo.",
            ));
        }
        let mut samples = reader.samples::<i16>();
        let mut position = 0;
        loop {
            context.cancellation_check()?;
            if context.stop.is_cancelled() {
                break;
            }
            let mut frame = Vec::with_capacity(self.frame_samples);
            for _ in 0..self.frame_samples {
                let Some(left) = samples.next() else {
                    break;
                };
                let left = left
                    .map_err(|_| CoreError::new("invalid_wav", "Truncated WAV samples."))?
                    as f32
                    / 32768.0;
                let value = if spec.channels == 2 {
                    let right = samples
                        .next()
                        .ok_or_else(|| CoreError::new("invalid_wav", "Incomplete stereo frame."))?
                        .map_err(|_| CoreError::new("invalid_wav", "Truncated WAV samples."))?
                        as f32
                        / 32768.0;
                    (left + right) * 0.5
                } else {
                    left
                };
                frame.push(value);
            }
            if frame.is_empty() {
                break;
            }
            let count = frame.len();
            context
                .send(
                    "audio.frame",
                    Payload::Audio(AudioFrame {
                        start_sample: position,
                        sample_rate: 16000,
                        channels: 1,
                        samples: Arc::new(frame),
                    }),
                )
                .await?;
            position += count as u64;
            tokio::task::yield_now().await;
        }
        Ok(())
    }
}

pub struct PcmFactory;
impl ModuleFactory for PcmFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "pcm".into(),
            kind: "audioSource".into(),
            description: "Externally supplied binary PCM frames.".into(),
            consumes: vec![],
            produces: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            parameters: json!({"type":"object"}),
            external_input: true,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(PcmSource))
    }
}
struct PcmSource;
#[async_trait]
impl Module for PcmSource {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let mut input = context.external_input.take().ok_or_else(|| {
            CoreError::new("input_unavailable", "External PCM queue was not prepared.")
        })?;
        let mut expected = None;
        let mut stopping = false;
        loop {
            let payload = tokio::select! {_=context.cancellation.cancelled()=>return Err(CoreError::canceled()),_=context.stop.cancelled(), if !stopping => {stopping=true;input.close();continue;},item=input.recv()=>item};
            let Some(Payload::Audio(frame)) = payload else {
                break;
            };
            if expected.is_some_and(|next| next != frame.start_sample) {
                return Err(CoreError::new(
                    "audio_discontinuity",
                    "Input frames must be contiguous; an audio gap was detected.",
                ));
            }
            expected = Some(frame.start_sample + frame.samples.len() as u64);
            context.send("audio.frame", Payload::Audio(frame)).await?;
        }
        Ok(())
    }
}
