use async_trait::async_trait;
use serde_json::json;
use sonatry_runtime::*;
use std::{sync::Arc, time::Duration};

struct TextFactory;
impl ModuleFactory for TextFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "test-text".into(),
            kind: "speechRecognizer".into(),
            description: "Synthetic contract check, not ASR.".into(),
            consumes: vec![PortDefinition::new("speech.segment", "speech.segment.v1")],
            produces: vec![PortDefinition::new(
                "transcript.segment",
                "transcript.segment.v1",
            )],
            parameters: json!({}),
            external_input: false,
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(TextModule {
            revisions: instance
                .settings
                .get("revisions")
                .map_or_else(|| vec![1], |v| serde_json::from_value(v.clone()).unwrap()),
        }))
    }
}
struct TextModule {
    revisions: Vec<u32>,
}
#[async_trait]
impl Module for TextModule {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(Payload::Speech(s)) = context.receive("speech.segment").await? {
            for &revision in &self.revisions {
                context
                    .send(
                        "transcript.segment",
                        Payload::Transcript(TranscriptSegment {
                            segment_id: s.id,
                            session_id: context.session_id,
                            track_id: s.track_id.clone(),
                            start_us: s.start_us,
                            end_us: s.end_us,
                            text: format!("{} samples", s.samples.len()),
                            language: "en".into(),
                            speaker_id: None,
                            revision,
                            is_final: true,
                        }),
                    )
                    .await?;
            }
        }
        Ok(())
    }
}
fn engine() -> Arc<Engine> {
    engine_with_revisions(&[1])
}
fn engine_with_revisions(revisions: &[u32]) -> Arc<Engine> {
    let mut registry = ModuleRegistry::default();
    registry
        .register(Arc::new(sonatry_audio_wav::PcmFactory))
        .unwrap();
    registry
        .register(Arc::new(sonatry_segmentation_fixed::FixedFactory))
        .unwrap();
    registry.register(Arc::new(TextFactory)).unwrap();
    Engine::new(registry,serde_json::from_value(json!({"plugins":{"source":{"type":"pcm"},"window":{"type":"fixed"},"asr":{"type":"test-text","settings":{"revisions":revisions}}}})).unwrap()).unwrap()
}
fn request() -> SessionRequest {
    serde_json::from_value(json!({"title":"contract","profile":{"id":"test","recognizerId":"asr","segmenterId":"window","chunkSeconds":1,"pipeline":{
        "nodes":[{"id":"source","moduleId":"$source"},{"id":"window","moduleId":"window"},{"id":"text","moduleId":"asr"}],
        "connections":[{"fromNode":"source","fromPort":"audio.frame","toNode":"window","toPort":"audio.frame"},{"fromNode":"window","fromPort":"speech.segment","toNode":"text","toPort":"speech.segment"}],
        "outputs":[{"nodeId":"text","port":"transcript.segment","name":"transcript"}]}},"tracks":[{"id":"track","sourceId":"source","offsetUs":250000}]})).unwrap()
}
async fn running(session: &Session) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.snapshot().state != SessionState::Running {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
async fn finished(session: &Session) {
    tokio::time::timeout(Duration::from_secs(2), session.wait())
        .await
        .unwrap();
}
fn frame(start: u64, count: usize) -> AudioFrame {
    AudioFrame {
        start_sample: start,
        sample_rate: 16000,
        channels: 1,
        samples: Arc::new(vec![0.25; count]),
    }
}

#[tokio::test]
async fn sessions_are_independent_and_stop_flushes_tail() {
    let engine = engine();
    let first = engine.create_session(request()).unwrap();
    let second = engine.create_session(request()).unwrap();
    first.start().unwrap();
    second.start().unwrap();
    running(&first).await;
    running(&second).await;
    first.write_audio("track", frame(0, 1600)).await.unwrap();
    second.write_audio("track", frame(0, 16000)).await.unwrap();
    second
        .write_audio("track", frame(16000, 3200))
        .await
        .unwrap();
    first.cancel().await;
    tokio::time::timeout(Duration::from_secs(2), second.stop())
        .await
        .unwrap();
    assert_eq!(first.snapshot().state, SessionState::Canceled);
    assert_eq!(second.snapshot().state, SessionState::Completed);
    let text = second.transcript();
    assert_eq!(text.len(), 2);
    assert_eq!(text[0].start_us, 250000);
    assert_eq!(text[1].text, "3200 samples");
    engine.close().await;
}

#[tokio::test]
async fn binary_input_completion_and_invalid_frames_are_explicit() {
    let engine = engine();
    let session = engine.create_session(request()).unwrap();
    session.start().unwrap();
    running(&session).await;
    let mut invalid = frame(0, 1);
    invalid.sample_rate = 48000;
    assert_eq!(
        session
            .write_audio("track", invalid)
            .await
            .unwrap_err()
            .code,
        "invalid_audio"
    );
    session.write_audio("track", frame(0, 12)).await.unwrap();
    session.complete_input("track").unwrap();
    finished(&session).await;
    assert_eq!(session.transcript()[0].text, "12 samples");
    assert_eq!(session.events(999, 1).unwrap_err().code, "invalid_cursor");
    engine.close().await;
}

#[tokio::test]
async fn engine_drop_cancels_sessions_without_a_reference_cycle() {
    let engine = engine();
    let weak = Arc::downgrade(&engine);
    let session = engine.create_session(request()).unwrap();
    session.start().unwrap();
    running(&session).await;
    drop(engine);
    finished(&session).await;
    assert!(weak.upgrade().is_none());
    assert_eq!(session.snapshot().state, SessionState::Canceled);
}

#[tokio::test]
async fn invalid_graphs_are_rejected_before_processing() {
    let engine = engine();
    let mut request = request();
    request.profile.pipeline.as_mut().unwrap().connections[0].to_port = "speech.segment".into();
    assert_eq!(
        engine.create_session(request).err().unwrap().code,
        "invalid_pipeline"
    );
    let mut request = request_from_value();
    request.profile.pipeline.as_mut().unwrap().nodes[0].module_id = "missing".into();
    assert_eq!(
        engine.create_session(request).err().unwrap().code,
        "module_unavailable"
    );
    engine.close().await;
}
fn request_from_value() -> SessionRequest {
    request()
}

#[tokio::test]
async fn cancel_before_start_and_double_start_do_not_hang() {
    let engine = engine();
    let session = engine.create_session(request()).unwrap();
    session.cancel().await;
    assert!(session.start().is_err());
    let second = engine.create_session(request()).unwrap();
    second.start().unwrap();
    assert!(second.start().is_err());
    second.cancel().await;
    assert_eq!(second.snapshot().state, SessionState::Canceled);
    engine.close().await;
}

#[tokio::test]
async fn named_audio_is_opt_in_binary_and_survives_an_undersized_read() {
    let engine = engine();
    let mut request = request();
    request
        .profile
        .pipeline
        .as_mut()
        .unwrap()
        .outputs
        .push(PipelineOutput {
            node_id: "source".into(),
            port: "audio.frame".into(),
            name: "archive.audio".into(),
        });
    let session = engine.create_session(request).unwrap();
    session.start().unwrap();
    running(&session).await;
    session.write_audio("track", frame(0, 1600)).await.unwrap();
    session.complete_input("track").unwrap();
    finished(&session).await;
    assert_eq!(session.read_audio(1).unwrap_err().code, "buffer_too_small");
    let output = session.read_audio(1600).unwrap().unwrap();
    assert_eq!(output.name, "archive.audio");
    assert_eq!(output.track_id, "track");
    assert_eq!(output.frame.samples.as_slice(), &[0.25; 1600]);
    assert!(session.read_audio(1600).unwrap().is_none());
    engine.close().await;
}

#[tokio::test]
async fn a_paused_audio_consumer_can_resume_without_losing_frames() {
    let engine = engine();
    let mut request = request();
    request
        .profile
        .pipeline
        .as_mut()
        .unwrap()
        .outputs
        .push(PipelineOutput {
            node_id: "source".into(),
            port: "audio.frame".into(),
            name: "archive.audio".into(),
        });
    let session = engine.create_session(request).unwrap();
    session.start().unwrap();
    running(&session).await;
    let producer = session.clone();
    let write = tokio::spawn(async move {
        for index in 0..140 {
            producer
                .write_audio("track", frame(index * 160, 160))
                .await
                .unwrap();
        }
        producer.complete_input("track").unwrap();
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let count = session
                .events(0, 1024)
                .unwrap()
                .events
                .into_iter()
                .filter(|event| event.payload["name"] == "archive.audio")
                .count();
            if count == 128 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let mut starts = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            while let Some(output) = session.read_audio(160).unwrap() {
                starts.push(output.frame.start_sample);
            }
            if session.snapshot().state.terminal() {
                while let Some(output) = session.read_audio(160).unwrap() {
                    starts.push(output.frame.start_sample);
                }
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    write.await.unwrap();
    assert_eq!(session.snapshot().state, SessionState::Completed);
    assert_eq!(
        starts,
        (0..140).map(|index| index * 160).collect::<Vec<_>>()
    );
    engine.close().await;
}

#[tokio::test]
async fn a_slow_audio_consumer_gets_an_explicit_overrun() {
    let engine = engine();
    let mut request = request();
    request
        .profile
        .pipeline
        .as_mut()
        .unwrap()
        .outputs
        .push(PipelineOutput {
            node_id: "source".into(),
            port: "audio.frame".into(),
            name: "archive.audio".into(),
        });
    let session = engine.create_session(request).unwrap();
    session.start().unwrap();
    running(&session).await;
    for index in 0..140 {
        if session
            .write_audio("track", frame(index * 160, 160))
            .await
            .is_err()
        {
            break;
        }
    }
    finished(&session).await;
    assert_eq!(session.snapshot().state, SessionState::Failed);
    assert_eq!(
        session.snapshot().failure.unwrap().code,
        "audio_output_overrun"
    );
    let mut frames = 0;
    while session.read_audio(160).unwrap().is_some() {
        frames += 1;
    }
    assert_eq!(frames, 128);
    engine.close().await;
}

#[test]
fn speech_timestamps_and_provided_settings_are_checked() {
    let mut track = request().tracks.remove(0);
    track.offset_us = i64::MAX as u64;
    assert_eq!(
        SpeechSegment::from_samples(&track, 0, vec![0.0; 160])
            .unwrap_err()
            .code,
        "invalid_audio"
    );
    let instance: PluginInstance = serde_json::from_value(
        json!({"type":"test","settings":{"threads":"wrong","useGpu":"perhaps"}}),
    )
    .unwrap();
    assert!(instance.integer("threads", 4).is_err());
    assert!(instance.boolean("useGpu", false).is_err());
}

#[tokio::test]
async fn transcript_revisions_match_storage_cas_without_inventing_history() {
    for (revisions, expected) in [
        (vec![3], SessionState::Failed),
        (vec![1, 3], SessionState::Failed),
        (vec![1, 2], SessionState::Completed),
        (vec![1, 1], SessionState::Completed),
    ] {
        let engine = engine_with_revisions(&revisions);
        let session = engine.create_session(request()).unwrap();
        session.start().unwrap();
        running(&session).await;
        session.write_audio("track", frame(0, 1600)).await.unwrap();
        session.complete_input("track").unwrap();
        finished(&session).await;
        assert_eq!(session.snapshot().state, expected, "{revisions:?}");
        if expected == SessionState::Failed {
            assert_eq!(
                session.snapshot().failure.unwrap().code,
                "invalid_transcript_revision"
            );
        } else {
            assert_eq!(session.transcript()[0].revision, *revisions.last().unwrap());
        }
        engine.close().await;
    }
}

#[test]
fn transcript_revision_fits_all_binding_contracts() {
    let payload = |revision| {
        Payload::Transcript(TranscriptSegment {
            segment_id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            track_id: "test".into(),
            start_us: 0,
            end_us: 100,
            text: "text".into(),
            language: "en".into(),
            speaker_id: None,
            revision,
            is_final: true,
        })
    };
    assert!(payload(MAX_REVISION).validate().is_ok());
    assert!(payload(MAX_REVISION + 1).validate().is_err());
}
