fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=upstream/c-api.h");
    let bindings = bindgen::Builder::default().header("upstream/c-api.h")
        .allowlist_function("SherpaOnnx(GetVersionStr|CreateOfflineRecognizer|DestroyOfflineRecognizer|CreateOfflineStream|DestroyOfflineStream|AcceptWaveformOffline|DecodeOfflineStream|GetOfflineStreamResultAsJson|DestroyOfflineStreamResultJson|CreateVoiceActivityDetector|DestroyVoiceActivityDetector|VoiceActivityDetectorAcceptWaveform|VoiceActivityDetectorEmpty|VoiceActivityDetectorFront|VoiceActivityDetectorPop|VoiceActivityDetectorFlush|DestroySpeechSegment)")
        .allowlist_function("SherpaOnnx(CreateOnlineRecognizer|DestroyOnlineRecognizer|CreateOnlineStream|DestroyOnlineStream|OnlineStreamAcceptWaveform|OnlineStreamInputFinished|IsOnlineStreamReady|DecodeOnlineStream|OnlineStreamIsEndpoint|OnlineStreamReset|GetOnlineStreamResult|DestroyOnlineRecognizerResult)")
        .dynamic_library_name("SherpaApi").dynamic_link_require_all(true)
        .derive_default(true).generate_comments(false).layout_tests(false).generate()?;
    bindings
        .write_to_file(std::path::PathBuf::from(std::env::var("OUT_DIR")?).join("bindings.rs"))?;
    Ok(())
}
