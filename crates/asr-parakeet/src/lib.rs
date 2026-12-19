//! Replaceable local Parakeet TDT v3 speech recognizer.
use async_trait::async_trait;
use serde_json::{Value, json};
use sonatry_core::*;
use sonatry_sherpa_runtime::{Api, Recognizer};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

type Models = Arc<Mutex<HashMap<String, Arc<Mutex<Recognizer>>>>>;
#[derive(Default)]
pub struct ParakeetFactory {
    models: Models,
}
impl ModuleFactory for ParakeetFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "parakeet".into(),
            kind: "speechRecognizer".into(),
            description: "Local Parakeet TDT v3 through sherpa-onnx 2.0.3.".into(),
            consumes: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({"type":"object","required":["encoderPath","decoderPath","joinerPath","tokensPath"],"properties":{
            "encoderPath":{"type":"string"},"decoderPath":{"type":"string"},"joinerPath":{"type":"string"},"tokensPath":{"type":"string"},"libraryPath":{"type":"string"},"threads":{"type":"integer","minimum":1,"maximum":32,"default":2}}}),
            external_input: false,
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let paths = [
            instance.resolve_path("encoderPath")?,
            instance.resolve_path("decoderPath")?,
            instance.resolve_path("joinerPath")?,
            instance.resolve_path("tokensPath")?,
        ];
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
        let threads = instance.integer("threads", 2)?;
        if !(1..=32).contains(&threads) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Parakeet threads requires 1–32.",
            ));
        }
        let key = format!("{paths:?}|{library:?}|{threads}");
        Ok(Box::new(ParakeetModule {
            paths,
            library,
            threads: threads as i32,
            key,
            models: self.models.clone(),
        }))
    }
}
struct ParakeetModule {
    paths: [PathBuf; 4],
    library: PathBuf,
    threads: i32,
    key: String,
    models: Models,
}
#[async_trait]
impl Module for ParakeetModule {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(payload) = context.receive("speech.segment").await? {
            let Payload::Speech(segment) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Parakeet requires speech segments.",
                ));
            };
            let permit = tokio::select! {_=context.cancellation.cancelled()=>return Err(CoreError::canceled()),p=context.compute.clone().acquire_owned()=>p.map_err(|_|CoreError::canceled())?};
            let paths = self.paths.clone();
            let library = self.library.clone();
            let threads = self.threads;
            let key = self.key.clone();
            let models = self.models.clone();
            let cancellation = context.cancellation.clone();
            let samples = segment.samples.clone();
            let result = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                let model = {
                    let mut cache = models
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(model) = cache.get(&key) {
                        model.clone()
                    } else {
                        let model = Arc::new(Mutex::new(Recognizer::new(
                            Api::load(&library)?,
                            paths.each_ref().map(PathBuf::as_path),
                            threads,
                        )?));
                        cache.insert(key, model.clone());
                        model
                    }
                };
                let mut model = model
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                // sherpa has no decode cancellation API; retain buffers and model until it returns.
                let json = model.recognize(&samples)?;
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                let value: Value = serde_json::from_str(&json)
                    .map_err(|e| CoreError::new("recognition_failed", e.to_string()))?;
                let text = value
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        CoreError::new("recognition_failed", "Parakeet returned no text.")
                    })?
                    .trim()
                    .to_owned();
                if text.len() > 1_048_576 {
                    return Err(CoreError::new(
                        "transcript_limit",
                        "Parakeet result is too large.",
                    ));
                }
                Ok(text)
            })
            .await
            .map_err(|_| CoreError::new("recognition_failed", "Parakeet worker panicked."))??;
            if !result.is_empty() {
                context
                    .send(
                        "transcript.segment",
                        Payload::Transcript(TranscriptSegment {
                            segment_id: segment.id,
                            session_id: context.session_id,
                            track_id: segment.track_id,
                            start_us: segment.start_us,
                            end_us: segment.end_us,
                            text: result,
                            language: context.profile.language.clone(),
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
