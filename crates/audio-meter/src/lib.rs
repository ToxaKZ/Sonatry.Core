//! Measures signal amplitude. These metrics do not estimate acoustic noise.
use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;

pub struct AudioMeterFactory;
impl ModuleFactory for AudioMeterFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "audio-meter".into(),
            kind: "pipeline".into(),
            description: "RMS, peak and a 16-bin absolute amplitude histogram.".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![
                PortDefinition::new("audio.frame", "audio.frame.v1"),
                PortDefinition::new("audio.meter", "json.v1"),
            ],
            parameters: json!({"type":"object"}),
            external_input: false,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(AudioMeter))
    }
}
struct AudioMeter;
#[async_trait]
impl Module for AudioMeter {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(payload) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Meter requires audio frames.",
                ));
            };
            if frame.samples.is_empty()
                || frame.samples.iter().any(|v| !v.is_finite())
                || frame.sample_rate == 0
                || frame.channels == 0
            {
                return Err(CoreError::new(
                    "invalid_audio",
                    "Meter requires complete finite audio frames.",
                ));
            }
            let mut squares = 0.0;
            let mut peak = 0.0_f32;
            let mut histogram = [0_u32; 16];
            for sample in frame.samples.iter() {
                let amplitude = sample.abs();
                squares += f64::from(*sample).powi(2);
                peak = peak.max(amplitude);
                histogram[((amplitude * 16.0) as usize).min(15)] += 1;
            }
            let position = u128::from(frame.start_sample) * 1_000_000
                / u128::from(frame.sample_rate)
                + u128::from(context.track.offset_us);
            if position > u128::from(MAX_TIME_US) {
                return Err(CoreError::new(
                    "invalid_audio",
                    "Meter time exceeds the shared timestamp range.",
                ));
            }
            let position = u64::try_from(position)
                .map_err(|_| CoreError::new("invalid_audio", "Meter time overflow."))?;
            context.send("audio.meter",Payload::Json(json!({"trackId":context.track.id,"positionUs":position,"sampleCount":frame.samples.len(),"rms":(squares/frame.samples.len() as f64).sqrt(),"peak":peak,"histogram":histogram}))).await?;
            context.send("audio.frame", Payload::Audio(frame)).await?;
        }
        Ok(())
    }
}
