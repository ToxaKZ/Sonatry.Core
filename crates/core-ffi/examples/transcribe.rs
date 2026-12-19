use serde_json::json;
use sonatry_runtime::*;
use std::{path::PathBuf, sync::Arc};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() != 2 {
        return Err("Usage: transcribe MODEL.bin INPUT.wav".into());
    }
    let model = PathBuf::from(&arguments[0]).canonicalize()?;
    let input = PathBuf::from(&arguments[1]).canonicalize()?;
    let mut modules = ModuleRegistry::default();
    modules.register(Arc::new(sonatry_audio_wav::WavFactory))?;
    modules.register(Arc::new(sonatry_segmentation_fixed::FixedFactory))?;
    modules.register(Arc::new(sonatry_asr_whisper::WhisperFactory::default()))?;
    let configuration = serde_json::from_value(json!({"plugins": {
        "input": {"type": "wav"},
        "window": {"type": "fixed"},
        "asr": {"type": "whisper", "settings": {"modelPath": model, "threads": 4}}
    }}))?;
    let engine = Engine::new(modules, configuration)?;
    let outcome = async {
        let request = serde_json::from_value(json!({
            "title": "WAV transcription",
            "profile": {"id": "example", "recognizerId": "asr", "chunkSeconds": 15,
                "pipeline": {
                    "nodes": [
                        {"id": "source", "moduleId": "$source"},
                        {"id": "window", "moduleId": "window"},
                        {"id": "asr", "moduleId": "asr"}
                    ],
                    "connections": [
                        {"fromNode": "source", "fromPort": "audio.frame", "toNode": "window", "toPort": "audio.frame"},
                        {"fromNode": "window", "fromPort": "speech.segment", "toNode": "asr", "toPort": "speech.segment"}
                    ],
                    "outputs": [{"nodeId": "asr", "port": "transcript.segment", "name": "transcript"}]
                }},
            "tracks": [{"id": "audio", "sourceId": "input", "location": input}]
        })).map_err(|error| CoreError::new("invalid_request", error.to_string()))?;
        let session = engine.create_session(request)?;
        session.start()?;
        session.wait().await;
        let snapshot = session.snapshot();
        if let Some(failure) = snapshot.failure {return Err(failure);}
        Ok(json!({"schemaVersion": 1, "session": snapshot, "segments": session.transcript()}))
    }.await;
    engine.close().await;
    println!("{}", serde_json::to_string_pretty(&outcome?)?);
    Ok(())
}
