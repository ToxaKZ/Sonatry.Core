#![cfg(any(target_os = "macos", target_os = "linux"))]

mod support;

use std::{collections::HashMap, sync::Arc, time::Duration};

use serde_json::json;
use sonatry_core::*;
use sonatry_plugin_loader::load_audio_module;
use support::{fixture::TestLibrary, sink::Sink, source::Source};

fn make_engine(factory: Arc<dyn ModuleFactory>, gain: f64, sink: Sink) -> Arc<Engine> {
    let mut registry = ModuleRegistry::default();
    registry.register(Arc::new(Source)).unwrap();
    registry.register(factory).unwrap();
    registry.register(Arc::new(sink)).unwrap();
    let plugins = HashMap::from([
        (
            "source".into(),
            PluginInstance {
                type_id: "test.source".into(),
                enabled: true,
                base_directory: Default::default(),
                settings: json!({}),
            },
        ),
        (
            "gain".into(),
            PluginInstance {
                type_id: "example.gain".into(),
                enabled: true,
                base_directory: Default::default(),
                settings: json!({"gain": gain}),
            },
        ),
        (
            "sink".into(),
            PluginInstance {
                type_id: "test.sink".into(),
                enabled: true,
                base_directory: Default::default(),
                settings: json!({}),
            },
        ),
    ]);
    Engine::new(
        registry,
        EngineConfiguration {
            plugins,
            ..Default::default()
        },
    )
    .unwrap()
}

fn session(engine: &Arc<Engine>) -> Session {
    let pipeline = PipelineDefinition {
        nodes: vec![
            PipelineNode {
                id: "source".into(),
                module_id: "source".into(),
            },
            PipelineNode {
                id: "gain".into(),
                module_id: "gain".into(),
            },
            PipelineNode {
                id: "sink".into(),
                module_id: "sink".into(),
            },
        ],
        connections: vec![
            PipelineConnection {
                from_node: "source".into(),
                from_port: "audio.frame".into(),
                to_node: "gain".into(),
                to_port: "audio.frame".into(),
            },
            PipelineConnection {
                from_node: "gain".into(),
                from_port: "audio.frame".into(),
                to_node: "sink".into(),
                to_port: "audio.frame".into(),
            },
        ],
        outputs: vec![PipelineOutput {
            node_id: "sink".into(),
            port: "probe".into(),
            name: "probe".into(),
        }],
    };
    engine
        .create_session(SessionRequest {
            title: "Native gain fixture".into(),
            profile: SessionProfile {
                id: "fixture".into(),
                recognizer_id: "unused".into(),
                segmenter_id: "unused".into(),
                language: "en".into(),
                chunk_seconds: 5,
                audio_queue_capacity: 2,
                pipeline: Some(pipeline),
            },
            tracks: vec![TrackInput {
                id: "input".into(),
                source_id: "source".into(),
                location: String::new(),
                offset_us: 0,
                pipeline: None,
            }],
        })
        .unwrap()
}

async fn finish(session: &Session) {
    tokio::time::timeout(Duration::from_secs(5), session.wait())
        .await
        .unwrap();
}

#[tokio::test]
async fn external_gain_adds_its_schema_and_changes_real_audio_in_the_graph() {
    let fixture = TestLibrary::compile(&[]);
    let factory = load_audio_module(&fixture.path).unwrap();
    let definition = factory.definition();
    assert_eq!(definition.id, "example.gain");
    assert_eq!(definition.parameters["properties"]["gain"]["maximum"], 4);
    let sink = Sink::default();
    let engine = make_engine(factory, 2.0, sink.clone());
    let session = session(&engine);
    session.start().unwrap();
    finish(&session).await;
    assert_eq!(session.snapshot().state, SessionState::Completed);
    assert_eq!(*sink.0.lock().unwrap(), [0.5, -0.5, 1.0]);
    assert!(
        session
            .events(0, 100)
            .unwrap()
            .events
            .iter()
            .any(|event| event.r#type == "pipeline.output")
    );
    engine.close().await;
}

#[test]
fn incompatible_abi_and_ports_are_rejected_before_instantiation() {
    for (define, code) in [
        ("SONATRY_PLUGIN_TEST_ABI=2", "unsupported_plugin_abi"),
        (
            "SONATRY_PLUGIN_TEST_BAD_SCHEMA",
            "invalid_plugin_descriptor",
        ),
    ] {
        let fixture = TestLibrary::compile(&[define]);
        let error = match load_audio_module(&fixture.path) {
            Ok(_) => panic!("invalid descriptor was accepted"),
            Err(error) => error,
        };
        assert_eq!(error.code, code);
    }
    assert_eq!(
        load_audio_module(std::path::Path::new("relative-plugin.dylib"))
            .err()
            .unwrap()
            .code,
        "plugin_load_failed"
    );
}

#[tokio::test]
async fn invalid_configuration_and_output_fail_the_session_without_truncating_audio() {
    for (defines, gain, expected) in [
        (&[][..], 99.0, "plugin_create_failed"),
        (
            &["SONATRY_PLUGIN_TEST_BAD_WRITTEN"][..],
            2.0,
            "invalid_plugin_output",
        ),
    ] {
        let fixture = TestLibrary::compile(defines);
        let engine = make_engine(
            load_audio_module(&fixture.path).unwrap(),
            gain,
            Sink::default(),
        );
        let session = session(&engine);
        session.start().unwrap();
        finish(&session).await;
        assert_eq!(session.snapshot().failure.unwrap().code, expected);
        engine.close().await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn cancellation_waits_for_a_callback_without_blocking_the_executor_or_destroying_live_state()
{
    let fixture = TestLibrary::compile(&["SONATRY_PLUGIN_TEST_HOOKS"]);
    // SAFETY: The fixture was compiled above; its test exports read atomic counters.
    let hooks = unsafe { libloading::Library::new(&fixture.path) }.unwrap();
    // SAFETY: Both symbols have the declared C signature and remain pinned by hooks.
    let (processing, destroyed) = unsafe {
        (
            *hooks
                .get::<unsafe extern "C" fn() -> u32>(b"gain_test_processing\0")
                .unwrap(),
            *hooks
                .get::<unsafe extern "C" fn() -> u32>(b"gain_test_destroyed\0")
                .unwrap(),
        )
    };
    let engine = make_engine(
        load_audio_module(&fixture.path).unwrap(),
        2.0,
        Sink::default(),
    );
    let session = session(&engine);
    session.start().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        // SAFETY: hooks pins this atomic-read callback throughout the test.
        while unsafe { processing() } == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    let canceled = session.clone();
    let cancel = tokio::spawn(async move {
        canceled.cancel().await;
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    // SAFETY: hooks still pins the callback; it reads an atomic counter.
    assert_eq!(unsafe { destroyed() }, 0);
    assert!(!cancel.is_finished());
    tokio::time::timeout(Duration::from_secs(5), cancel)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.snapshot().state, SessionState::Canceled);
    // SAFETY: hooks remains alive, and all native processing has completed.
    assert_eq!(unsafe { destroyed() }, 1);
    engine.close().await;
}
