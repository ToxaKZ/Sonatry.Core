use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;
use std::{
    collections::HashMap,
    ffi::c_void,
    fs::File,
    io::Read,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

type Models = Arc<Mutex<HashMap<(PathBuf, bool), Arc<WhisperContext>>>>;

#[derive(Default)]
pub struct WhisperFactory {
    models: Models,
}

impl ModuleFactory for WhisperFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "whisper".into(),
            kind: "speechRecognizer".into(),
            description: "Local Whisper inference; model weights stay on this machine.".into(),
            consumes: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({"type":"object","required":["modelPath"],"properties":{
                "modelPath":{"type":"string"},"threads":{"type":"integer","minimum":1,"maximum":32,"default":4},
                "useGpu":{"type":"boolean","default":false}}}),
            external_input: false,
        }
    }

    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        static LOGGING: std::sync::Once = std::sync::Once::new();
        LOGGING.call_once(whisper_rs::install_logging_hooks);
        let threads = instance.integer("threads", 4)?;
        if !(1..=32).contains(&threads) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Whisper threads requires 1–32.",
            ));
        }
        let gpu = instance.boolean("useGpu", false)?;
        Ok(Box::new(WhisperRecognizer {
            path: instance.resolve_path("modelPath")?,
            threads: threads as i32,
            gpu,
            models: self.models.clone(),
        }))
    }
}

struct WhisperRecognizer {
    path: PathBuf,
    threads: i32,
    gpu: bool,
    models: Models,
}

#[async_trait]
impl Module for WhisperRecognizer {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(payload) = context.receive("speech.segment").await? {
            let Payload::Speech(segment) = payload else {
                return Err(CoreError::new(
                    "invalid_payload",
                    "Whisper requires speech segments.",
                ));
            };
            if segment.sample_rate != 16_000
                || segment.samples.is_empty()
                || segment.samples.len() > 480_000
            {
                return Err(CoreError::new(
                    "unsupported_audio",
                    "Whisper accepts 1–480000 mono samples at 16 kHz.",
                ));
            }
            let permit = tokio::select! {
                _ = context.cancellation.cancelled() => return Err(CoreError::canceled()),
                permit = context.compute.clone().acquire_owned() => permit.map_err(|_|CoreError::canceled())?,
            };
            let path = self.path.clone();
            let gpu = self.gpu;
            let threads = self.threads;
            let models = self.models.clone();
            let cancellation = context.cancellation.clone();
            let language = context.profile.language.clone();
            let session_id = context.session_id;
            let segments = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                let model = {
                    let mut cache = models
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let key = (path.clone(), gpu);
                    if let Some(model) = cache.get(&key) {
                        model.clone()
                    } else {
                        check_model_header(File::open(&path).map_err(|error| {
                            CoreError::new("model_load_failed", error.to_string())
                        })?)?;
                        let mut parameters = WhisperContextParameters::default();
                        parameters.use_gpu(gpu);
                        let model = Arc::new(
                            WhisperContext::new_with_params(&path, parameters)
                                .map_err(|e| CoreError::new("model_load_failed", e.to_string()))?,
                        );
                        cache.insert(key, model.clone());
                        model
                    }
                };
                let mut state = model
                    .create_state()
                    .map_err(|e| CoreError::new("recognition_failed", e.to_string()))?;
                let mut parameters = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
                parameters.set_n_threads(threads);
                parameters.set_no_context(true);
                parameters.set_print_progress(false);
                parameters.set_print_realtime(false);
                parameters.set_print_timestamps(false);
                parameters.set_print_special(false);
                parameters.set_language(if language == "auto" {
                    None
                } else {
                    Some(&language)
                });
                // SAFETY: full is synchronous; the stack token outlives every callback and is only read.
                unsafe {
                    parameters.set_abort_callback(Some(abort));
                    parameters.set_abort_callback_user_data(
                        (&cancellation as *const CancellationToken)
                            .cast_mut()
                            .cast(),
                    );
                }
                let result = state.full(parameters, &segment.samples);
                if cancellation.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                result.map_err(|e| CoreError::new("recognition_failed", e.to_string()))?;
                let detected = whisper_rs::get_lang_str(state.full_lang_id_from_state())
                    .unwrap_or(&language)
                    .to_owned();
                let mut output = Vec::new();
                let mut characters = 0;
                for part in state.as_iter() {
                    let text = part
                        .to_str_lossy()
                        .map_err(|e| CoreError::new("recognition_failed", e.to_string()))?
                        .trim()
                        .to_owned();
                    if text.is_empty() {
                        continue;
                    }
                    characters += text.len();
                    if output.len() >= 1024 || characters > 1_048_576 {
                        return Err(CoreError::new(
                            "transcript_limit",
                            "Whisper output exceeded a segment limit.",
                        ));
                    }
                    let start_us = segment
                        .start_us
                        .saturating_add(
                            (part.start_timestamp().max(0) as u64).saturating_mul(10_000),
                        )
                        .min(segment.end_us.saturating_sub(1));
                    let end_us = segment
                        .start_us
                        .saturating_add((part.end_timestamp().max(0) as u64).saturating_mul(10_000))
                        .min(segment.end_us)
                        .max(start_us.saturating_add(1));
                    output.push(TranscriptSegment {
                        segment_id: if output.is_empty() {
                            segment.id
                        } else {
                            Uuid::new_v4()
                        },
                        session_id,
                        track_id: segment.track_id.clone(),
                        start_us,
                        end_us,
                        text,
                        language: detected.clone(),
                        speaker_id: None,
                        revision: 1,
                        is_final: true,
                    });
                }
                Ok(output)
            })
            .await
            .map_err(|_| CoreError::new("recognition_failed", "Whisper worker panicked."))??;
            // The inference permit was released before downstream output can apply backpressure.
            for segment in segments {
                context
                    .send("transcript.segment", Payload::Transcript(segment))
                    .await?;
            }
        }
        Ok(())
    }
}

fn check_model_header(mut model: impl Read) -> CoreResult<()> {
    let mut magic = [0; 4];
    let mut vocabulary = [0; 4];
    model
        .read_exact(&mut magic)
        .and_then(|()| model.read_exact(&mut vocabulary))
        .map_err(|error| CoreError::new("model_load_failed", error.to_string()))?;
    if u32::from_le_bytes(magic) != 0x6767_6d6c {
        return Err(CoreError::new(
            "model_load_failed",
            "Whisper requires a whisper.cpp GGML model.",
        ));
    }
    // whisper.cpp derives the language count from n_vocab and assumes each language ID exists.
    let max_vocabulary = 51_766 + (whisper_rs::get_lang_max_id() + 1);
    if i32::from_le_bytes(vocabulary) > max_vocabulary {
        return Err(CoreError::new(
            "model_load_failed",
            "This Whisper vocabulary exceeds whisper.cpp's language table. Use the original checkpoint with a compatible recognizer.",
        ));
    }
    Ok(())
}

unsafe extern "C" fn abort(data: *mut c_void) -> bool {
    // SAFETY: run passes a live CancellationToken to the synchronous decoder.
    unsafe { (&*data.cast::<CancellationToken>()).is_cancelled() }
}

#[cfg(test)]
mod tests {
    use super::check_model_header;

    #[test]
    fn rejects_custom_vocabulary_before_native_load() {
        let header =
            |vocabulary: i32| [0x6767_6d6cu32.to_le_bytes(), vocabulary.to_le_bytes()].concat();
        assert!(check_model_header(header(51_866).as_slice()).is_ok());
        let error = check_model_header(header(53_474).as_slice()).unwrap_err();
        assert_eq!(error.code, "model_load_failed");
    }
}
