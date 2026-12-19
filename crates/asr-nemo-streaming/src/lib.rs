//! Streaming NeMo transducer over canonical 16 kHz PCM frames.
use async_trait::async_trait;
use serde_json::json;
use sonatry_core::{
    AudioFrame, CoreError, CoreResult, MAX_TIME_US, Module, ModuleContext, ModuleDefinition,
    ModuleFactory, Payload, PluginInstance, PortDefinition, TranscriptSegment,
};
use sonatry_sherpa_runtime::{Api, OnlineRecognizer};
use std::{ops::Range, path::PathBuf, sync::Arc};

pub struct NemoStreamingFactory;

impl ModuleFactory for NemoStreamingFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "nemo-streaming".into(),
            kind: "speechRecognizer".into(),
            description: "Streaming NeMo transducer through sherpa-onnx.".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({"type":"object","required":["encoderPath","decoderPath","joinerPath","tokensPath"],
            "properties":{
                "encoderPath":{"type":"string"},"decoderPath":{"type":"string"},
                "joinerPath":{"type":"string"},"tokensPath":{"type":"string"},
                "libraryPath":{"type":"string"},
                "threads":{"type":"integer","minimum":1,"maximum":32,"default":2},
                "featureDimension":{"type":"integer","enum":[80,128],"default":128}
            }}),
            external_input: false,
        }
    }

    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let threads = instance.integer("threads", 2)?;
        let feature_dimension = instance.integer("featureDimension", 128)?;
        if !(1..=32).contains(&threads) || ![80, 128].contains(&feature_dimension) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Set threads to 1–32 and featureDimension to 80 or 128.",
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
        Ok(Box::new(StreamingModule {
            library,
            paths: [
                instance.resolve_path("encoderPath")?,
                instance.resolve_path("decoderPath")?,
                instance.resolve_path("joinerPath")?,
                instance.resolve_path("tokensPath")?,
            ],
            threads: threads as i32,
            feature_dimension: feature_dimension as i32,
        }))
    }
}

struct StreamingModule {
    library: PathBuf,
    paths: [PathBuf; 4],
    threads: i32,
    feature_dimension: i32,
}

struct Utterance {
    samples: Range<u64>,
    text: String,
}

struct Stream {
    recognizer: OnlineRecognizer,
    start: u64,
    next: u64,
}

impl Stream {
    fn accept(&mut self, frame: AudioFrame) -> CoreResult<Vec<Utterance>> {
        if frame.start_sample != self.next || frame.sample_rate != 16000 || frame.channels != 1 {
            return Err(CoreError::new(
                "invalid_audio",
                "NeMo streaming requires continuous 16 kHz mono audio.",
            ));
        }
        let mut completed = Vec::new();
        for block in frame.samples.chunks(1600) {
            self.next = self
                .next
                .checked_add(block.len() as u64)
                .ok_or_else(|| CoreError::new("invalid_audio", "Audio position overflowed."))?;
            if let Some(text) = self.recognizer.accept(block)? {
                completed.push(Utterance {
                    samples: self.start..self.next,
                    text,
                });
                self.start = self.next;
            }
        }
        Ok(completed)
    }
}

#[async_trait]
impl Module for StreamingModule {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        let settings = Arc::new(*self);
        let mut stream: Option<Stream> = None;
        loop {
            let frame = match context.receive("audio.frame").await? {
                Some(Payload::Audio(frame)) => Some(frame),
                Some(_) => {
                    return Err(CoreError::new(
                        "invalid_payload",
                        "NeMo streaming requires audio frames.",
                    ));
                }
                None if stream.is_none() => break,
                None => None,
            };
            let done = frame.is_none();
            let permit = tokio::select! {
                _ = context.cancellation.cancelled() => return Err(CoreError::canceled()),
                permit = context.compute.clone().acquire_owned() => permit
                    .map_err(|_| CoreError::new("engine_closed", "Inference is unavailable."))?,
            };
            let settings = settings.clone();
            let chunk_seconds = context.profile.chunk_seconds;
            let cancel = context.cancellation.clone();
            let (next_stream, utterances) = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if cancel.is_cancelled() {
                    return Err(CoreError::canceled());
                }
                if let Some(frame) = frame {
                    let mut stream = match stream {
                        Some(stream) => stream,
                        None => Stream {
                            recognizer: OnlineRecognizer::new(
                                Api::load(&settings.library)?,
                                settings.paths.each_ref().map(PathBuf::as_path),
                                settings.threads,
                                settings.feature_dimension,
                                chunk_seconds,
                            )?,
                            start: frame.start_sample,
                            next: frame.start_sample,
                        },
                    };
                    let utterances = stream.accept(frame)?;
                    Ok((Some(stream), utterances))
                } else if let Some(mut stream) = stream {
                    let text = stream.recognizer.finish()?;
                    Ok((
                        None,
                        vec![Utterance {
                            samples: stream.start..stream.next,
                            text,
                        }],
                    ))
                } else {
                    Ok((None, Vec::new()))
                }
            })
            .await
            .map_err(|_| {
                CoreError::new("recognition_failed", "NeMo streaming worker panicked.")
            })??;
            context.cancellation_check()?;
            stream = next_stream;
            for utterance in utterances {
                if utterance.text.is_empty() || utterance.samples.is_empty() {
                    continue;
                }
                let position = |sample| {
                    let time = u128::from(sample) * 1_000_000 / 16000
                        + u128::from(context.track.offset_us);
                    if time > u128::from(MAX_TIME_US) {
                        return Err(CoreError::new(
                            "invalid_audio",
                            "Audio time exceeds the supported range.",
                        ));
                    }
                    Ok(time as u64)
                };
                context
                    .send(
                        "transcript.segment",
                        Payload::Transcript(TranscriptSegment {
                            segment_id: uuid::Uuid::new_v4(),
                            session_id: context.session_id,
                            track_id: context.track.id.clone(),
                            start_us: position(utterance.samples.start)?,
                            end_us: position(utterance.samples.end)?,
                            text: utterance.text,
                            language: if context.profile.language == "auto" {
                                "und".into()
                            } else {
                                context.profile.language.clone()
                            },
                            speaker_id: None,
                            revision: 1,
                            is_final: true,
                        }),
                    )
                    .await?;
            }
            if done {
                break;
            }
        }
        Ok(())
    }
}
