//! Simple energy VAD. Its threshold depends on the selected audio source.
use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;
use std::collections::VecDeque;

pub struct EnergyFactory;
impl ModuleFactory for EnergyFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "energy-vad".into(),
            kind: "speechSegmenter".into(),
            description: "RMS threshold segmentation with preroll and silence padding.".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            parameters: json!({"type":"object","properties":{"rmsThreshold":{"type":"number","default":0.015},"preRollMilliseconds":{"type":"integer","default":150},"silenceMilliseconds":{"type":"integer","default":500}}}),
            external_input: false,
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let threshold = instance.number("rmsThreshold", 0.015)?;
        let preroll = instance.number("preRollMilliseconds", 150.0)?;
        let silence = instance.number("silenceMilliseconds", 500.0)?;
        if !(0.00001..1.0).contains(&threshold)
            || !(0.0..=500.0).contains(&preroll)
            || !(100.0..=2000.0).contains(&silence)
            || preroll.fract() != 0.0
            || silence.fract() != 0.0
        {
            return Err(CoreError::new(
                "invalid_configuration",
                "Invalid energy VAD threshold or duration.",
            ));
        }
        Ok(Box::new(EnergySegmenter {
            threshold: threshold * threshold,
            preroll: preroll as usize * 16,
            silence: silence as usize * 16,
        }))
    }
}
struct EnergySegmenter {
    threshold: f64,
    preroll: usize,
    silence: usize,
}
#[async_trait]
impl Module for EnergySegmenter {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let maximum = context.profile.chunk_seconds as usize * 16000;
        let mut preroll = VecDeque::<f32>::with_capacity(self.preroll);
        let mut speech = Vec::with_capacity(maximum);
        let mut start = 0;
        let mut silent = 0;
        let mut expected = None;
        while let Some(payload) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Energy VAD requires audio frames.",
                ));
            };
            if frame.sample_rate != 16000
                || frame.channels != 1
                || frame.samples.is_empty()
                || frame.samples.iter().any(|v| !v.is_finite())
                || expected.is_some_and(|next| next != frame.start_sample)
            {
                return Err(CoreError::new(
                    "invalid_audio",
                    "Energy VAD requires contiguous finite mono 16 kHz frames.",
                ));
            }
            expected = frame.start_sample.checked_add(frame.samples.len() as u64);
            if expected.is_none() {
                return Err(CoreError::new("invalid_audio", "Sample position overflow."));
            }
            for (index, block) in frame.samples.chunks(160).enumerate() {
                context.cancellation_check()?;
                let voiced = block.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>()
                    / block.len() as f64
                    >= self.threshold;
                let position = frame.start_sample + index as u64 * 160;
                if speech.is_empty() {
                    if !voiced {
                        preroll.extend(block.iter().copied());
                        while preroll.len() > self.preroll {
                            preroll.pop_front();
                        }
                        continue;
                    }
                    start = position.saturating_sub(preroll.len() as u64);
                    speech.extend(preroll.drain(..));
                }
                for samples in block.chunks(maximum - speech.len()) {
                    speech.extend_from_slice(samples);
                    silent = if voiced { 0 } else { silent + samples.len() };
                    if speech.len() == maximum || silent >= self.silence {
                        let count = speech.len();
                        let samples = std::mem::replace(&mut speech, Vec::with_capacity(maximum));
                        context
                            .send(
                                "speech.segment",
                                Payload::Speech(SpeechSegment::from_samples(
                                    &context.track,
                                    start,
                                    samples,
                                )?),
                            )
                            .await?;
                        start += count as u64;
                        silent = 0;
                    }
                }
            }
        }
        if !speech.is_empty() {
            context
                .send(
                    "speech.segment",
                    Payload::Speech(SpeechSegment::from_samples(&context.track, start, speech)?),
                )
                .await?;
        }
        Ok(())
    }
}
