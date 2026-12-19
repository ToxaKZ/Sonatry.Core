#![cfg(unix)]
mod support;
use sonatry_audio_macos::{CaptureKind, discover_devices};
use sonatry_core::SessionState;
use support::*;

#[tokio::test]
async fn two_tracks_share_one_helper_and_stop_drains_tail() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("invocations.jsonl");
    let engine = engine(0);
    let session = engine
        .create_session(request(&format!("fixture-log:{}", log.display()), true))
        .unwrap();
    session.start().unwrap();
    wait_frames(&session, 2).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), session.stop())
        .await
        .unwrap();
    assert_eq!(session.snapshot().state, SessionState::Completed);
    let launches = std::fs::read_to_string(log).unwrap();
    assert_eq!(launches.lines().count(), 1);
    let launch: serde_json::Value = serde_json::from_str(launches.lines().next().unwrap()).unwrap();
    assert_eq!(launch["tracks"].as_array().unwrap().len(), 2);
    let frames = session
        .events(0, 1024)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event.r#type == "pipeline.output")
        .map(|event| event.payload["value"].clone())
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 4);
    for track in ["microphone", "system"] {
        let frames = frames
            .iter()
            .filter(|frame| frame["trackId"] == track)
            .collect::<Vec<_>>();
        assert_eq!(frames[0]["startSample"], 0);
        assert_eq!(frames[0]["sampleCount"], 1600);
        assert_eq!(frames[1]["startSample"], 1600);
        assert_eq!(frames[1]["sampleCount"], 320);
        assert_eq!(frames[1]["lastSample"], 0.5);
    }
    engine.close().await;
}

#[tokio::test]
async fn cancel_reaps_one_helper_without_stopping_another_session() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("cancelled.jsonl");
    let engine = engine(0);
    let first = engine
        .create_session(request(&format!("fixture-log:{}", log.display()), false))
        .unwrap();
    let second = engine.create_session(request("synthetic", false)).unwrap();
    first.start().unwrap();
    second.start().unwrap();
    wait_frames(&first, 1).await;
    wait_frames(&second, 1).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), first.cancel())
        .await
        .unwrap();
    assert_eq!(first.snapshot().state, SessionState::Canceled);
    assert!(!second.snapshot().state.terminal());
    let launch: serde_json::Value =
        serde_json::from_str(std::fs::read_to_string(log).unwrap().trim()).unwrap();
    let pid = launch["pid"].as_u64().unwrap();
    assert!(
        !std::process::Command::new("/bin/kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    second.stop().await;
    assert_eq!(second.snapshot().state, SessionState::Completed);
    engine.close().await;
}

#[tokio::test]
async fn protocol_gap_and_overrun_fail_without_hiding_audio_loss() {
    for (device, code, delay) in [
        ("gap", "capture_discontinuity", 0),
        ("bad-ready", "capture_protocol_error", 0),
        ("overrun", "capture_overrun", 0),
    ] {
        let engine = engine(delay);
        let session = engine.create_session(request(device, false)).unwrap();
        session.start().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), session.wait())
            .await
            .unwrap();
        assert_eq!(session.snapshot().state, SessionState::Failed);
        assert_eq!(session.snapshot().failure.unwrap().code, code);
        engine.close().await;
    }
}

#[tokio::test]
async fn a_burst_waits_for_both_capture_consumers_and_drains_on_stop() {
    let engine = engine(20);
    let session = engine.create_session(request("burst", true)).unwrap();
    session.start().unwrap();
    wait_frames(&session, 2).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), session.stop())
        .await
        .unwrap();
    assert_eq!(session.snapshot().state, SessionState::Completed);
    let events = session.events(0, 1024).unwrap().events;
    for track in ["microphone", "system"] {
        let starts = events
            .iter()
            .filter(|event| event.payload["value"]["trackId"] == track)
            .map(|event| event.payload["value"]["startSample"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            starts,
            (0..14).map(|index| index * 1600).collect::<Vec<_>>()
        );
    }
    engine.close().await;
}

#[tokio::test]
async fn discovery_uses_the_same_bounded_helper_protocol() {
    let result = discover_devices(
        &helper(),
        CaptureKind::Microphone,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(result.devices.len(), 1);
    assert_eq!(result.permission.state, "fixture");
}
