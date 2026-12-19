//! Streaming Silero VAD adapter with bounded speech windows and tail flushing.
use async_trait::async_trait;
use serde_json::{Value, json};
use sonatry_core::*;
use sonatry_sherpa_runtime::{Api, Vad};
use std::path::PathBuf;

pub struct SileroFactory;
impl ModuleFactory for SileroFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "silero-vad".into(),
            kind: "speechSegmenter".into(),
            description: "Local Silero ONNX VAD through sherpa-onnx 2.0.3.".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            parameters: json!({"type":"object","required":["modelPath"],"properties":{
            "modelPath":{"type":"string"},"libraryPath":{"type":"string"},"threshold":{"type":"number","minimum":0.01,"maximum":0.99,"default":0.5},"minimumSpeechMilliseconds":{"type":"integer","default":250},"minimumSilenceMilliseconds":{"type":"integer","default":350},"threads":{"type":"integer","minimum":1,"maximum":32,"default":1}}}),
            external_input: false,
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let threshold = instance.number("threshold", 0.5)?;
        let speech = instance.number("minimumSpeechMilliseconds", 250.0)?;
        let silence = instance.number("minimumSilenceMilliseconds", 350.0)?;
        let threads = instance.number("threads", 1.0)?;
        if !(0.01..=0.99).contains(&threshold)
            || !(50.0..=2000.0).contains(&speech)
            || !(50.0..=2000.0).contains(&silence)
            || !(1.0..=32.0).contains(&threads)
            || threads.fract() != 0.0
        {
            return Err(CoreError::new(
                "invalid_configuration",
                "Invalid Silero threshold, duration or thread count.",
            ));
        }
        let library = if instance
            .settings
            .get("libraryPath")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            instance.resolve_path("libraryPath")?
        } else {
            std::env::var_os("SONATRY_SHERPA_LIBRARY")
                .map(PathBuf::from)
                .ok_or_else(|| {
                    CoreError::new(
                        "sherpa_unavailable",
                        "Configure libraryPath or SONATRY_SHERPA_LIBRARY.",
                    )
                })?
        };
        Ok(Box::new(SileroModule {
            model: instance.resolve_path("modelPath")?,
            library,
            threshold: threshold as f32,
            speech: speech as f32 / 1000.0,
            silence: silence as f32 / 1000.0,
            threads: threads as i32,
        }))
    }
}
struct SileroModule {
    model: PathBuf,
    library: PathBuf,
    threshold: f32,
    speech: f32,
    silence: f32,
    threads: i32,
}
#[async_trait]
impl Module for SileroModule {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let maximum = context.profile.chunk_seconds as usize * 16000;
        let max_seconds = context.profile.chunk_seconds as f32 + 3.0;
        let mut detector = tokio::task::spawn_blocking(move || {
            Vad::new(
                Api::load(&self.library)?,
                &self.model,
                self.threshold,
                self.silence,
                self.speech,
                max_seconds,
                self.threads,
            )
        })
        .await
        .map_err(|_| {
            CoreError::new("vad_processing_failed", "Silero initialization panicked.")
        })??;
        let mut expected = None;
        let mut origin = 0;
        let mut received = 0_u64;
        let mut emitted = 0_u64;
        let mut window = Vec::with_capacity(512);
        let mut since_flush = 0;
        while let Some(payload) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Silero requires audio frames.",
                ));
            };
            if frame.sample_rate != 16000
                || frame.channels != 1
                || expected.is_some_and(|next| next != frame.start_sample)
            {
                return Err(CoreError::new(
                    "audio_discontinuity",
                    "Silero requires contiguous mono 16 kHz frames.",
                ));
            }
            if expected.is_none() {
                origin = frame.start_sample;
            }
            expected = Some(frame.start_sample + frame.samples.len() as u64);
            let mut offset = 0;
            while offset < frame.samples.len() {
                let count = (512 - window.len()).min(frame.samples.len() - offset);
                window.extend_from_slice(&frame.samples[offset..offset + count]);
                offset += count;
                received += count as u64;
                if window.len() != 512 {
                    continue;
                }
                since_flush += 512;
                let flush = since_flush >= maximum;
                if flush {
                    since_flush = 0;
                }
                let input = std::mem::replace(&mut window, Vec::with_capacity(512));
                let (next, segments) = tokio::task::spawn_blocking(move || {
                    detector.accept(&input)?;
                    if flush {
                        detector.flush();
                    }
                    let segments = detector.take_segments()?;
                    Ok::<_, CoreError>((detector, segments))
                })
                .await
                .map_err(|_| {
                    CoreError::new("vad_processing_failed", "Silero worker panicked.")
                })??;
                detector = next;
                emit(&context, segments, origin, received, &mut emitted, maximum).await?;
            }
        }
        context.cancellation_check()?;
        let segments = tokio::task::spawn_blocking(move || {
            if !window.is_empty() {
                detector.accept(&window)?;
            }
            detector.flush();
            detector.take_segments()
        })
        .await
        .map_err(|_| CoreError::new("vad_processing_failed", "Silero flush panicked."))??;
        emit(&context, segments, origin, received, &mut emitted, maximum).await?;
        Ok(())
    }
}
async fn emit(
    context: &ModuleContext,
    segments: Vec<(u64, Vec<f32>)>,
    origin: u64,
    received: u64,
    emitted: &mut u64,
    maximum: usize,
) -> CoreResult<()> {
    for (start, samples) in segments {
        let mut begin = start.max(*emitted);
        let end = (start + samples.len() as u64).min(received);
        while begin < end {
            let count = (end - begin).min(maximum as u64) as usize;
            let offset = (begin - start) as usize;
            let position = origin
                .checked_add(begin)
                .ok_or_else(|| CoreError::new("invalid_audio", "Audio time overflow."))?;
            let segment = SpeechSegment::from_samples(
                &context.track,
                position,
                samples[offset..offset + count].to_vec(),
            )?;
            context
                .send("speech.segment", Payload::Speech(segment))
                .await?;
            begin += count as u64;
            *emitted = begin;
        }
    }
    Ok(())
}
