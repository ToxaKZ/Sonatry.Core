//! Checked ownership wrappers for the pinned sherpa-onnx 2.0.3 C API.
#[allow(
    warnings,
    reason = "Generated upstream C declarations and symbol loader."
)]
mod bindings {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
mod online;
use bindings::*;
pub use online::OnlineRecognizer;
use sonatry_types::{CoreError, CoreResult};
use std::{
    ffi::{CStr, CString},
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

pub struct Api {
    functions: SherpaApi,
}
impl Api {
    pub fn load(path: &Path) -> CoreResult<Arc<Self>> {
        static LIBRARIES: OnceLock<Mutex<std::collections::HashMap<std::path::PathBuf, Arc<Api>>>> =
            OnceLock::new();
        let path = path
            .canonicalize()
            .map_err(|e| CoreError::new("sherpa_unavailable", e.to_string()))?;
        let mut libraries = LIBRARIES
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(api) = libraries.get(&path) {
            return Ok(api.clone());
        }
        let api = Self::open(&path)?;
        // ONNX Runtime can own process-wide worker threads, so its library remains pinned.
        libraries.insert(path, api.clone());
        Ok(api)
    }
    fn open(path: &Path) -> CoreResult<Arc<Self>> {
        // SAFETY: this explicit path is a trusted native plugin; bindgen resolves all required symbols.
        let functions = unsafe { SherpaApi::new(path) }
            .map_err(|e| CoreError::new("sherpa_unavailable", e.to_string()))?;
        // SAFETY: GetVersionStr returns static NUL-terminated bytes in the loaded library.
        let pointer = unsafe { functions.SherpaOnnxGetVersionStr() };
        if pointer.is_null() {
            return Err(CoreError::new(
                "incompatible_sherpa",
                "Missing sherpa version.",
            ));
        }
        let version = unsafe { CStr::from_ptr(pointer) }.to_string_lossy();
        if version != "2.0.3" {
            return Err(CoreError::new(
                "incompatible_sherpa",
                format!("Expected sherpa-onnx 2.0.3, found {version}."),
            ));
        }
        Ok(Arc::new(Self { functions }))
    }
}

fn cpath(path: &Path) -> CoreResult<CString> {
    CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| CoreError::new("invalid_configuration", "Model path contains NUL."))
}

pub struct Recognizer {
    api: Arc<Api>,
    handle: *const SherpaOnnxOfflineRecognizer,
}
// SAFETY: a recognizer is only accessed through &mut self; native decoding permits thread migration.
unsafe impl Send for Recognizer {}
impl Recognizer {
    pub fn new(api: Arc<Api>, paths: [&Path; 4], threads: i32) -> CoreResult<Self> {
        for path in paths {
            if !path.is_file() {
                return Err(CoreError::new(
                    "model_missing",
                    format!("Model file is missing: {}", path.display()),
                ));
            }
        }
        let [encoder, decoder, joiner, tokens] = paths.map(cpath);
        let (encoder, decoder, joiner, tokens) = (encoder?, decoder?, joiner?, tokens?);
        let mut config = SherpaOnnxOfflineRecognizerConfig::default();
        config.feat_config.sample_rate = 16000;
        config.feat_config.feature_dim = 80;
        config.model_config.transducer.encoder = encoder.as_ptr();
        config.model_config.transducer.decoder = decoder.as_ptr();
        config.model_config.transducer.joiner = joiner.as_ptr();
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.num_threads = threads;
        config.model_config.provider = c"cpu".as_ptr();
        config.model_config.model_type = c"nemo_transducer".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        Self::create(api, &config)
    }

    pub fn new_qwen3(
        api: Arc<Api>,
        paths: [&Path; 4],
        threads: i32,
        max_new_tokens: i32,
    ) -> CoreResult<Self> {
        if paths[..3].iter().any(|path| !path.is_file())
            || ["vocab.json", "merges.txt", "tokenizer_config.json"]
                .iter()
                .any(|file| !paths[3].join(file).is_file())
        {
            return Err(CoreError::new(
                "model_missing",
                "Qwen3-ASR requires three ONNX files and a tokenizer directory containing vocab.json, merges.txt and tokenizer_config.json.",
            ));
        }
        let [frontend, encoder, decoder, tokenizer] = paths.map(cpath);
        let (frontend, encoder, decoder, tokenizer) = (frontend?, encoder?, decoder?, tokenizer?);
        let mut config = SherpaOnnxOfflineRecognizerConfig::default();
        config.feat_config.sample_rate = 16000;
        config.feat_config.feature_dim = 128;
        config.model_config.num_threads = threads;
        config.model_config.provider = c"cpu".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        config.model_config.qwen3_asr = SherpaOnnxOfflineQwen3ASRModelConfig {
            conv_frontend: frontend.as_ptr(),
            encoder: encoder.as_ptr(),
            decoder: decoder.as_ptr(),
            tokenizer: tokenizer.as_ptr(),
            max_total_len: 1024,
            max_new_tokens,
            temperature: 0.000001,
            top_p: 0.8,
            seed: 42,
            ..Default::default()
        };
        Self::create(api, &config)
    }

    fn create(api: Arc<Api>, config: &SherpaOnnxOfflineRecognizerConfig) -> CoreResult<Self> {
        // SAFETY: config and path strings live through creation; sherpa copies their values.
        let handle = unsafe { api.functions.SherpaOnnxCreateOfflineRecognizer(config) };
        if handle.is_null() {
            return Err(CoreError::new(
                "asr_initialization_failed",
                "Cannot initialize the sherpa-onnx recognizer.",
            ));
        }
        Ok(Self { api, handle })
    }
    pub fn recognize(&mut self, samples: &[f32]) -> CoreResult<String> {
        if samples.is_empty() || samples.len() > 480_000 || samples.iter().any(|v| !v.is_finite()) {
            return Err(CoreError::new(
                "invalid_audio",
                "The recognizer requires 1–480000 finite mono samples.",
            ));
        }
        // SAFETY: the live recognizer owns its new stream; the sample slice remains valid during decode.
        unsafe {
            let stream = self
                .api
                .functions
                .SherpaOnnxCreateOfflineStream(self.handle);
            if stream.is_null() {
                return Err(CoreError::new(
                    "recognition_failed",
                    "Cannot create a sherpa-onnx stream.",
                ));
            }
            self.api.functions.SherpaOnnxAcceptWaveformOffline(
                stream,
                16000,
                samples.as_ptr(),
                samples.len() as i32,
            );
            self.api
                .functions
                .SherpaOnnxDecodeOfflineStream(self.handle, stream);
            let result = self
                .api
                .functions
                .SherpaOnnxGetOfflineStreamResultAsJson(stream);
            let json = if result.is_null() {
                Err(CoreError::new(
                    "recognition_failed",
                    "The sherpa-onnx recognizer returned no result.",
                ))
            } else {
                Ok(CStr::from_ptr(result).to_string_lossy().into_owned())
            };
            if !result.is_null() {
                self.api
                    .functions
                    .SherpaOnnxDestroyOfflineStreamResultJson(result);
            }
            self.api.functions.SherpaOnnxDestroyOfflineStream(stream);
            json
        }
    }
}
impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: this unique live handle is destroyed once, before the library Arc is released.
        unsafe {
            self.api
                .functions
                .SherpaOnnxDestroyOfflineRecognizer(self.handle)
        }
    }
}

pub struct Vad {
    api: Arc<Api>,
    handle: *const SherpaOnnxVoiceActivityDetector,
}
// SAFETY: VAD state has exclusive access and sherpa allows moving the handle between workers.
unsafe impl Send for Vad {}
impl Vad {
    pub fn new(
        api: Arc<Api>,
        path: &Path,
        threshold: f32,
        silence: f32,
        speech: f32,
        max_seconds: f32,
        threads: i32,
    ) -> CoreResult<Self> {
        if !path.is_file() {
            return Err(CoreError::new("model_missing", "Silero model is missing."));
        }
        let model = cpath(path)?;
        let mut config = SherpaOnnxVadModelConfig {
            sample_rate: 16000,
            num_threads: threads,
            provider: c"cpu".as_ptr(),
            ..Default::default()
        };
        config.silero_vad = SherpaOnnxSileroVadModelConfig {
            model: model.as_ptr(),
            threshold,
            min_silence_duration: silence,
            min_speech_duration: speech,
            window_size: 512,
            max_speech_duration: max_seconds,
        };
        // SAFETY: config and model path are valid and copied during native creation.
        let handle = unsafe {
            api.functions
                .SherpaOnnxCreateVoiceActivityDetector(&config, max_seconds + 3.0)
        };
        if handle.is_null() {
            return Err(CoreError::new(
                "vad_initialization_failed",
                "Cannot initialize Silero.",
            ));
        }
        Ok(Self { api, handle })
    }
    pub fn accept(&mut self, samples: &[f32]) -> CoreResult<()> {
        if samples.len() > 480_000 || samples.iter().any(|v| !v.is_finite()) {
            return Err(CoreError::new("invalid_audio", "Invalid Silero samples."));
        }
        // SAFETY: the borrowed slice remains valid during the synchronous native call.
        unsafe {
            self.api
                .functions
                .SherpaOnnxVoiceActivityDetectorAcceptWaveform(
                    self.handle,
                    samples.as_ptr(),
                    samples.len() as i32,
                )
        };
        Ok(())
    }
    pub fn flush(&mut self) {
        // SAFETY: exclusive access to a live detector.
        unsafe {
            self.api
                .functions
                .SherpaOnnxVoiceActivityDetectorFlush(self.handle)
        }
    }
    pub fn take_segments(&mut self) -> CoreResult<Vec<(u64, Vec<f32>)>> {
        let mut segments = Vec::new();
        // SAFETY: each returned owned segment is copied and destroyed before its detector can change.
        unsafe {
            while self
                .api
                .functions
                .SherpaOnnxVoiceActivityDetectorEmpty(self.handle)
                == 0
            {
                let pointer = self
                    .api
                    .functions
                    .SherpaOnnxVoiceActivityDetectorFront(self.handle);
                if pointer.is_null() {
                    return Err(CoreError::new(
                        "vad_processing_failed",
                        "Silero returned no speech segment.",
                    ));
                }
                let segment = &*pointer;
                let result = if segment.start < 0
                    || segment.n <= 0
                    || segment.n > 960_000
                    || segment.samples.is_null()
                {
                    Err(CoreError::new(
                        "vad_processing_failed",
                        "Silero returned invalid speech bounds.",
                    ))
                } else {
                    Ok((
                        segment.start as u64,
                        std::slice::from_raw_parts(segment.samples, segment.n as usize).to_vec(),
                    ))
                };
                self.api.functions.SherpaOnnxDestroySpeechSegment(pointer);
                self.api
                    .functions
                    .SherpaOnnxVoiceActivityDetectorPop(self.handle);
                segments.push(result?);
                if segments.len() > 1024 {
                    return Err(CoreError::new(
                        "vad_processing_failed",
                        "Silero output limit exceeded.",
                    ));
                }
            }
        }
        Ok(segments)
    }
}
impl Drop for Vad {
    fn drop(&mut self) {
        // SAFETY: this unique live handle is destroyed exactly once before its library.
        unsafe {
            self.api
                .functions
                .SherpaOnnxDestroyVoiceActivityDetector(self.handle)
        }
    }
}
