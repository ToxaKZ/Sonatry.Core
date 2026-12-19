//! Local segment recognition with a Qwen3-ASR ONNX export.
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use sonatry_core::{
    CoreError, CoreResult, Module, ModuleContext, ModuleDefinition, ModuleFactory, Payload,
    PluginInstance, PortDefinition, TranscriptSegment,
};
use sonatry_sherpa_runtime::{Api, Recognizer};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

type Model = Arc<Mutex<Option<Recognizer>>>;

#[derive(Clone, Eq, Hash, PartialEq)]
struct Settings {
    library: PathBuf,
    paths: [PathBuf; 4],
    threads: i32,
    max_new_tokens: i32,
}

#[derive(Default)]
pub struct Qwen3Factory {
    models: Mutex<HashMap<Settings, Model>>,
}

impl ModuleFactory for Qwen3Factory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "qwen3-asr".into(),
            kind: "speechRecognizer".into(),
            description: "Local Qwen3-ASR through sherpa-onnx.".into(),
            consumes: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({"type":"object","required":["frontendPath","encoderPath","decoderPath","tokenizerDirectory"],
            "properties":{
                "frontendPath":{"type":"string"},"encoderPath":{"type":"string"},
                "decoderPath":{"type":"string"},"tokenizerDirectory":{"type":"string"},
                "libraryPath":{"type":"string"},
                "threads":{"type":"integer","minimum":1,"maximum":32,"default":2},
                "maxNewTokens":{"type":"integer","minimum":1,"maximum":512,"default":256}
            }}),
            external_input: false,
        }
    }

    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let threads = instance.integer("threads", 2)?;
        let max_new_tokens = instance.integer("maxNewTokens", 256)?;
        if !(1..=32).contains(&threads) || !(1..=512).contains(&max_new_tokens) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Qwen3-ASR requires threads in 1–32 and maxNewTokens in 1–512.",
            ));
        }
        let library = match instance
            .settings
            .get("libraryPath")
            .and_then(|value| value.as_str())
        {
            Some(path) if !path.trim().is_empty() => instance.resolve_path("libraryPath")?,
            _ => std::env::var_os("SONATRY_SHERPA_LIBRARY")
                .map(PathBuf::from)
                .ok_or_else(|| {
                    CoreError::new(
                        "sherpa_unavailable",
                        "Configure libraryPath or SONATRY_SHERPA_LIBRARY.",
                    )
                })?,
        };
        let settings = Settings {
            library,
            paths: [
                instance.resolve_path("frontendPath")?,
                instance.resolve_path("encoderPath")?,
                instance.resolve_path("decoderPath")?,
                instance.resolve_path("tokenizerDirectory")?,
            ],
            threads: threads as i32,
            max_new_tokens: max_new_tokens as i32,
        };
        let model = self
            .models
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(settings.clone())
            .or_default()
            .clone();
        Ok(Box::new(Qwen3Module { settings, model }))
    }
}

struct Qwen3Module {
    settings: Settings,
    model: Model,
}

#[derive(Deserialize)]
struct Recognition {
    text: String,
    #[serde(default)]
    lang: String,
}

impl Recognition {
    fn language(&self) -> &str {
        match self.lang.as_str() {
            "English" | "en" => "en",
            "Kazakh" | "kk" => "kk",
            "Russian" | "ru" => "ru",
            language
                if (2..=3).contains(&language.len())
                    && language.bytes().all(|byte| byte.is_ascii_lowercase()) =>
            {
                language
            }
            _ => "und",
        }
    }
}

#[async_trait]
impl Module for Qwen3Module {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(payload) = context.receive("speech.segment").await? {
            let Payload::Speech(segment) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Qwen3-ASR requires speech segments.",
                ));
            };
            let permit = tokio::select! {
                _ = context.cancellation.cancelled() => return Err(CoreError::canceled()),
                permit = context.compute.clone().acquire_owned() => permit
                    .map_err(|_| CoreError::new("engine_closed", "Inference is unavailable."))?,
            };
            let settings = self.settings.clone();
            let model = self.model.clone();
            let samples = segment.samples.clone();
            let cancellation = context.cancellation.clone();
            let recognition = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let mut slot = model
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                if slot.is_none() {
                    *slot = Some(Recognizer::new_qwen3(
                        Api::load(&settings.library)?,
                        settings.paths.each_ref().map(PathBuf::as_path),
                        settings.threads,
                        settings.max_new_tokens,
                    )?);
                }
                let recognizer = slot.as_mut().ok_or_else(|| {
                    CoreError::new("asr_initialization_failed", "Qwen3-ASR could not load.")
                })?;
                let result = recognizer.recognize(&samples)?;
                serde_json::from_str::<Recognition>(&result)
                    .map_err(|error| CoreError::new("recognition_failed", error.to_string()))
            })
            .await
            .map_err(|_| CoreError::new("recognition_failed", "Qwen3-ASR worker panicked."))??;
            context.cancellation_check()?;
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
                            language: recognition.language().to_owned(),
                            speaker_id: None,
                            revision: 1,
                            is_final: true,
                        }),
                    )
                    .await?;
            }
        }
        Ok(())
    }
}
