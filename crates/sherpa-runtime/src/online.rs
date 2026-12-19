use super::{Api, bindings::*, cpath};
use sonatry_types::{CoreError, CoreResult};
use std::{ffi::CStr, path::Path, sync::Arc};

/// Owns one streaming recognizer and its mutable stream.
pub struct OnlineRecognizer {
    api: Arc<Api>,
    recognizer: *const SherpaOnnxOnlineRecognizer,
    stream: *const SherpaOnnxOnlineStream,
}

// SAFETY: the recognizer and stream are exclusively owned; decoding uses &mut self.
unsafe impl Send for OnlineRecognizer {}

impl OnlineRecognizer {
    pub fn new(
        api: Arc<Api>,
        paths: [&Path; 4],
        threads: i32,
        feature_dimension: i32,
        chunk_seconds: u32,
    ) -> CoreResult<Self> {
        if paths.iter().any(|path| !path.is_file()) {
            return Err(CoreError::new(
                "model_missing",
                "Streaming ASR requires encoder, decoder, joiner and tokens files.",
            ));
        }
        let [encoder, decoder, joiner, tokens] = paths.map(cpath);
        let (encoder, decoder, joiner, tokens) = (encoder?, decoder?, joiner?, tokens?);
        let mut config = SherpaOnnxOnlineRecognizerConfig::default();
        config.feat_config.sample_rate = 16000;
        config.feat_config.feature_dim = feature_dimension;
        config.model_config.transducer = SherpaOnnxOnlineTransducerModelConfig {
            encoder: encoder.as_ptr(),
            decoder: decoder.as_ptr(),
            joiner: joiner.as_ptr(),
        };
        config.model_config.tokens = tokens.as_ptr();
        config.model_config.num_threads = threads;
        config.model_config.provider = c"cpu".as_ptr();
        config.decoding_method = c"greedy_search".as_ptr();
        config.enable_endpoint = 1;
        config.rule1_min_trailing_silence = 2.4;
        config.rule2_min_trailing_silence = 1.2;
        config.rule3_min_utterance_length = chunk_seconds as f32;
        // SAFETY: the configuration and its strings remain live while sherpa copies them.
        let recognizer = unsafe { api.functions.SherpaOnnxCreateOnlineRecognizer(&config) };
        if recognizer.is_null() {
            return Err(CoreError::new(
                "asr_initialization_failed",
                "Cannot open the streaming ONNX recognizer.",
            ));
        }
        // SAFETY: recognizer is valid and will outlive its stream.
        let stream = unsafe { api.functions.SherpaOnnxCreateOnlineStream(recognizer) };
        if stream.is_null() {
            // SAFETY: recognizer is uniquely owned and has no stream.
            unsafe { api.functions.SherpaOnnxDestroyOnlineRecognizer(recognizer) };
            return Err(CoreError::new(
                "asr_initialization_failed",
                "Cannot open the streaming ONNX stream.",
            ));
        }
        Ok(Self {
            api,
            recognizer,
            stream,
        })
    }

    pub fn accept(&mut self, samples: &[f32]) -> CoreResult<Option<String>> {
        if samples.is_empty()
            || samples.len() > 16000
            || samples.iter().any(|sample| !sample.is_finite())
        {
            return Err(CoreError::new(
                "invalid_audio",
                "Streaming ASR expects up to 16000 finite mono samples per block.",
            ));
        }
        // SAFETY: the recognizer, stream and sample slice remain live throughout this call.
        unsafe {
            let functions = &self.api.functions;
            functions.SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream,
                16000,
                samples.as_ptr(),
                samples.len() as i32,
            );
            self.decode_ready();
            if functions.SherpaOnnxOnlineStreamIsEndpoint(self.recognizer, self.stream) == 0 {
                return Ok(None);
            }
            let text = self.text()?;
            functions.SherpaOnnxOnlineStreamReset(self.recognizer, self.stream);
            Ok(Some(text))
        }
    }

    pub fn finish(&mut self) -> CoreResult<String> {
        // Pad the decoder's final chunk. The caller reports the end of real audio.
        let tail = [0.0_f32; 12800];
        // SAFETY: this call and decode use the same exclusive stream.
        unsafe {
            let functions = &self.api.functions;
            functions.SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream,
                16000,
                tail.as_ptr(),
                tail.len() as i32,
            );
            functions.SherpaOnnxOnlineStreamInputFinished(self.stream);
        }
        self.decode_ready();
        self.text()
    }

    fn decode_ready(&self) {
        // SAFETY: the handles are live and only accessed by the owning recognizer.
        unsafe {
            let functions = &self.api.functions;
            while functions.SherpaOnnxIsOnlineStreamReady(self.recognizer, self.stream) != 0 {
                functions.SherpaOnnxDecodeOnlineStream(self.recognizer, self.stream);
            }
        }
    }

    fn text(&self) -> CoreResult<String> {
        // SAFETY: copy the NUL-terminated result string before freeing its owning result.
        unsafe {
            let functions = &self.api.functions;
            let result = functions.SherpaOnnxGetOnlineStreamResult(self.recognizer, self.stream);
            if result.is_null() {
                return Err(CoreError::new(
                    "recognition_failed",
                    "Streaming ASR returned no result.",
                ));
            }
            let text = if (*result).text.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*result).text)
                    .to_string_lossy()
                    .trim()
                    .to_owned()
            };
            functions.SherpaOnnxDestroyOnlineRecognizerResult(result);
            Ok(text)
        }
    }
}

impl Drop for OnlineRecognizer {
    fn drop(&mut self) {
        // SAFETY: the handles are uniquely owned. Destroy the stream before its recognizer.
        unsafe {
            self.api
                .functions
                .SherpaOnnxDestroyOnlineStream(self.stream);
            self.api
                .functions
                .SherpaOnnxDestroyOnlineRecognizer(self.recognizer);
        }
    }
}
