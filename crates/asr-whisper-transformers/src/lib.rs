//! An optional local CPU recognizer for Whisper checkpoints with their own tokenizer.
mod worker;

use async_trait::async_trait;
use serde_json::json;
use sonatry_core::{
    CoreError, CoreResult, Module, ModuleContext, ModuleDefinition, ModuleFactory, Payload,
    PluginInstance, PortDefinition, TranscriptSegment,
};
use std::path::PathBuf;
use worker::Worker;

pub struct WhisperTransformersFactory;

impl ModuleFactory for WhisperTransformersFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "whisper-transformers".into(),
            kind: "speechRecognizer".into(),
            description: "Local Whisper Safetensors checkpoint with its original tokenizer.".into(),
            consumes: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({
                "type": "object", "required": ["modelDirectory"],
                "properties": {
                    "modelDirectory": {"type": "string"},
                    "threads": {"type": "integer", "minimum": 1, "maximum": 32, "default": 4}
                }
            }),
            external_input: false,
        }
    }

    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let threads = instance.integer("threads", 4)?;
        if !(1..=32).contains(&threads) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Whisper Transformers requires threads in 1–32.",
            ));
        }
        let model = instance.resolve_path("modelDirectory")?;
        if !model.join("model.safetensors").is_file()
            && !model.join("model.safetensors.index.json").is_file()
        {
            return Err(CoreError::new(
                "model_load_failed",
                "modelDirectory must contain a local Whisper Safetensors checkpoint.",
            ));
        }
        let python = std::env::var_os("SONATRY_WHISPER_TRANSFORMERS_PYTHON")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file())
            .ok_or_else(|| {
                CoreError::new(
                    "transformers_unavailable",
                    "Set SONATRY_WHISPER_TRANSFORMERS_PYTHON to the absolute path to Python with PyTorch and Transformers installed.",
                )
            })?;
        Ok(Box::new(WhisperTransformers {
            model,
            python,
            threads,
        }))
    }
}

struct WhisperTransformers {
    model: PathBuf,
    python: PathBuf,
    threads: u64,
}

#[async_trait]
impl Module for WhisperTransformers {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let mut worker = None;
        while let Some(payload) = context.receive("speech.segment").await? {
            let Payload::Speech(segment) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Whisper Transformers requires speech segments.",
                ));
            };
            if segment.sample_rate != 16_000
                || segment.samples.is_empty()
                || segment.samples.len() > 480_000
            {
                return Err(CoreError::new(
                    "unsupported_audio",
                    "Whisper Transformers accepts 1–480000 mono samples at 16 kHz.",
                ));
            }
            let recognition = {
                let _permit = tokio::select! {
                    _ = context.cancellation.cancelled() => return Err(CoreError::canceled()),
                    permit = context.compute.clone().acquire_owned() =>
                        permit.map_err(|_| CoreError::canceled())?,
                };
                let transcribe = async {
                    let process = match &mut worker {
                        Some(process) => process,
                        None => worker.insert(
                            Worker::start(
                                &self.python,
                                &self.model,
                                &context.profile.language,
                                self.threads,
                            )
                            .await?,
                        ),
                    };
                    process.transcribe(&segment.samples).await
                };
                tokio::select! {
                    _ = context.cancellation.cancelled() => return Err(CoreError::canceled()),
                    result = transcribe => result?,
                }
            };
            let text = recognition.text.trim();
            if !text.is_empty() {
                context
                    .send(
                        "transcript.segment",
                        Payload::Transcript(TranscriptSegment {
                            segment_id: segment.id,
                            session_id: context.session_id,
                            track_id: segment.track_id,
                            start_us: segment.start_us,
                            end_us: segment.end_us,
                            text: text.to_owned(),
                            language: recognition.language,
                            speaker_id: None,
                            revision: 1,
                            is_final: true,
                        }),
                    )
                    .await?;
            }
        }
        if let Some(process) = worker {
            process.finish().await?;
        }
        Ok(())
    }
}
