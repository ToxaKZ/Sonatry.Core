use serde_json::json;
use sonatry_runtime::*;
use std::{sync::Arc, time::Duration};

fn setup(segmenter: &str) -> (Arc<Engine>, SessionRequest) {
    let mut registry = ModuleRegistry::default();
    registry
        .register(Arc::new(sonatry_audio_wav::PcmFactory))
        .unwrap();
    registry
        .register(Arc::new(sonatry_audio_meter::AudioMeterFactory))
        .unwrap();
    registry
        .register(Arc::new(sonatry_segmentation_energy::EnergyFactory))
        .unwrap();
    let engine=Engine::new(registry,serde_json::from_value(json!({"plugins":{"pcm":{"type":"pcm"},"meter":{"type":"audio-meter"},"vad":{"type":"energy-vad"}}})).unwrap()).unwrap();
    let request=serde_json::from_value(json!({"title":"Measured synthetic signal","profile":{"id":"test","recognizerId":"unused","chunkSeconds":1,"pipeline":{"nodes":[{"id":"source","moduleId":"pcm"},{"id":"meter","moduleId":"meter"},{"id":"vad","moduleId":segmenter}],"connections":[{"fromNode":"source","fromPort":"audio.frame","toNode":"meter","toPort":"audio.frame"},{"fromNode":"meter","fromPort":"audio.frame","toNode":"vad","toPort":"audio.frame"}],"outputs":[{"nodeId":"meter","port":"audio.meter","name":"level"},{"nodeId":"vad","port":"speech.segment","name":"speech"}]}},"tracks":[{"id":"signal","sourceId":"pcm"}]})).unwrap();
    (engine, request)
}
#[tokio::test]
async fn meter_measures_signal_and_energy_vad_flushes_only_speech() {
    let (engine, request) = setup("vad");
    let session = engine.create_session(request).unwrap();
    session.start().unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.snapshot().state != SessionState::Running {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for (index, amplitude) in [0.0, 0.25, 0.0].into_iter().enumerate() {
        session
            .write_audio(
                "signal",
                AudioFrame {
                    start_sample: index as u64 * 1600,
                    sample_rate: 16000,
                    channels: 1,
                    samples: Arc::new(vec![amplitude; 1600]),
                },
            )
            .await
            .unwrap();
    }
    session.complete_input("signal").unwrap();
    tokio::time::timeout(Duration::from_secs(2), session.wait())
        .await
        .unwrap();
    assert_eq!(session.snapshot().state, SessionState::Completed);
    let events = session.events(0, 256).unwrap().events;
    let levels: Vec<_> = events
        .iter()
        .filter(|e| e.r#type == "pipeline.output" && e.payload["name"] == "level")
        .collect();
    assert_eq!(levels.len(), 3);
    let value = &levels[1].payload["value"];
    assert_eq!(value["rms"], 0.25);
    assert_eq!(value["peak"], 0.25);
    assert_eq!(value["histogram"][4], 1600);
    let speech: Vec<_> = events
        .iter()
        .filter(|e| e.r#type == "speech.segment")
        .collect();
    assert_eq!(speech.len(), 1);
    assert!(
        speech[0].payload["endUs"].as_u64().unwrap()
            > speech[0].payload["startUs"].as_u64().unwrap()
    );
    engine.close().await;
}
#[tokio::test]
async fn expired_event_history_requires_rehydration() {
    let mut registry = ModuleRegistry::default();
    registry
        .register(Arc::new(sonatry_audio_wav::PcmFactory))
        .unwrap();
    registry
        .register(Arc::new(sonatry_audio_meter::AudioMeterFactory))
        .unwrap();
    let engine = Engine::new(
        registry,
        serde_json::from_value(
            json!({"plugins":{"pcm":{"type":"pcm"},"meter":{"type":"audio-meter"}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let request:SessionRequest=serde_json::from_value(json!({"title":"Replay","profile":{"id":"test","recognizerId":"unused","pipeline":{"nodes":[{"id":"source","moduleId":"pcm"},{"id":"meter","moduleId":"meter"}],"connections":[{"fromNode":"source","fromPort":"audio.frame","toNode":"meter","toPort":"audio.frame"}],"outputs":[{"nodeId":"meter","port":"audio.meter","name":"level"}]}},"tracks":[{"id":"input","sourceId":"pcm"}]})).unwrap();
    let session = engine.create_session(request).unwrap();
    session.start().unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.snapshot().state != SessionState::Running {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for index in 0..4200 {
        session
            .write_audio(
                "input",
                AudioFrame {
                    start_sample: index,
                    sample_rate: 16000,
                    channels: 1,
                    samples: Arc::new(vec![0.1]),
                },
            )
            .await
            .unwrap();
    }
    session.complete_input("input").unwrap();
    tokio::time::timeout(Duration::from_secs(2), session.wait())
        .await
        .unwrap();
    assert_eq!(
        session.events(0, 256).unwrap_err().code,
        "replay_unavailable"
    );
    let sequence = session.snapshot().last_event_sequence;
    assert!(session.events(sequence, 1).unwrap().events.is_empty());
    engine.close().await;
}
