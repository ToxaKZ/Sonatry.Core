mod sink;
mod sink_factory;

use serde_json::json;
use sonatry_audio_macos::{CaptureKind, CaptureManager, MacOsCaptureFactory};
use sonatry_core::*;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

pub fn helper() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/capture-helper.py")
}

pub fn engine(delay: u64) -> Arc<Engine> {
    let manager = Arc::new(CaptureManager::default());
    let mut registry = ModuleRegistry::default();
    registry
        .register(Arc::new(MacOsCaptureFactory::new(
            CaptureKind::Microphone,
            manager.clone(),
        )))
        .unwrap();
    registry
        .register(Arc::new(MacOsCaptureFactory::new(
            CaptureKind::System,
            manager,
        )))
        .unwrap();
    registry
        .register(Arc::new(sink_factory::SinkFactory { delay }))
        .unwrap();
    let plugins = HashMap::from([
        (
            "mic".into(),
            instance(
                "macos-microphone",
                json!({"helperPath":helper(),"queueCapacity":2}),
            ),
        ),
        (
            "sys".into(),
            instance(
                "macos-system",
                json!({"helperPath":helper(),"queueCapacity":2}),
            ),
        ),
        ("sink".into(), instance("fixture-sink", json!({}))),
    ]);
    Engine::new(
        registry,
        EngineConfiguration {
            plugins,
            ..EngineConfiguration::default()
        },
    )
    .unwrap()
}

fn instance(type_id: &str, settings: serde_json::Value) -> PluginInstance {
    PluginInstance {
        type_id: type_id.into(),
        enabled: true,
        settings,
        base_directory: PathBuf::new(),
    }
}

pub fn request(device: &str, both: bool) -> SessionRequest {
    let mut tracks = vec![TrackInput {
        id: "microphone".into(),
        source_id: "mic".into(),
        location: device.into(),
        offset_us: 0,
        pipeline: None,
    }];
    if both {
        tracks.push(TrackInput {
            id: "system".into(),
            source_id: "sys".into(),
            location: device.into(),
            offset_us: 0,
            pipeline: None,
        });
    }
    serde_json::from_value(json!({"title":"Synthetic capture protocol test","tracks":tracks,"profile":{
        "id":"fixture","recognizerId":"sink","audioQueueCapacity":1,
        "pipeline":{"nodes":[{"id":"source","moduleId":"$source"},{"id":"sink","moduleId":"sink"}],
        "connections":[{"fromNode":"source","fromPort":"audio.frame","toNode":"sink","toPort":"audio.frame"}],
        "outputs":[{"nodeId":"sink","port":"observed","name":"captured"}]}
    }})).unwrap()
}

pub async fn wait_frames(session: &Session, count: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let events = session.events(0, 1024).unwrap();
            if events
                .events
                .iter()
                .filter(|event| event.r#type == "pipeline.output")
                .count()
                >= count
            {
                break;
            }
            assert!(
                !session.snapshot().state.terminal(),
                "Session ended before frames: {:?}",
                session.snapshot()
            );
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
