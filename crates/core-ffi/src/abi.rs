use serde_json::{Value, json};
use sonatry_runtime::*;
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::runtime::Runtime;
use uuid::Uuid;

static RUNTIME: OnceLock<Result<Runtime, CoreError>> = OnceLock::new();
static ENGINES: OnceLock<Mutex<HashMap<u64, Arc<Engine>>>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn engines() -> &'static Mutex<HashMap<u64, Arc<Engine>>> {
    ENGINES.get_or_init(Mutex::default)
}
fn runtime() -> CoreResult<&'static Runtime> {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .map_err(|e| CoreError::new("runtime_failed", e.to_string()))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[unsafe(no_mangle)]
pub extern "C" fn sonatry_core_abi_version() -> u32 {
    1
}

/// Calls ABI 1 using an UTF-8 JSON request. Free the returned string with sonatry_core_free.
///
/// # Safety
/// request must point to a readable NUL-terminated string for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sonatry_core_call(request: *const c_char) -> *mut c_char {
    boundary(|| {
        if request.is_null() {
            return Err(CoreError::new("invalid_request", "Request is null."));
        }
        // SAFETY: the caller provides a valid NUL-terminated string under the C ABI contract.
        let bytes = unsafe { CStr::from_ptr(request) }.to_bytes();
        if bytes.len() > 4_194_304 {
            return Err(CoreError::new(
                "request_limit",
                "JSON requests are limited to 4 MiB.",
            ));
        }
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|e| CoreError::new("invalid_request", e.to_string()))?;
        runtime()?.block_on(dispatch(value))
    })
}

/// Submits one binary mono PCM frame. Samples are copied before returning.
///
/// # Safety
/// IDs must be readable NUL-terminated UTF-8 strings. samples must contain sample_count readable,
/// aligned f32 values and must not be modified until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sonatry_core_write_audio(
    engine_id: u64,
    session_id: *const c_char,
    track_id: *const c_char,
    start_sample: u64,
    sample_rate: u32,
    channels: u16,
    samples: *const f32,
    sample_count: usize,
) -> *mut c_char {
    boundary(|| {
        if session_id.is_null()
            || track_id.is_null()
            || samples.is_null()
            || !(1..=480_000).contains(&sample_count)
            || !samples.is_aligned()
        {
            return Err(CoreError::new(
                "invalid_audio",
                "Provide identifiers and 1–480000 aligned samples.",
            ));
        }
        // SAFETY: readable ID strings and samples are required by the caller contract above.
        let (session, track, buffer) = unsafe {
            let session = CStr::from_ptr(session_id)
                .to_str()
                .map_err(|_| CoreError::new("invalid_request", "Invalid session UTF-8."))?;
            let track = CStr::from_ptr(track_id)
                .to_str()
                .map_err(|_| CoreError::new("invalid_request", "Invalid track UTF-8."))?;
            (
                parse_id(session)?,
                track,
                std::slice::from_raw_parts(samples, sample_count).to_vec(),
            )
        };
        let engine = get_engine(engine_id)?;
        runtime()?.block_on(engine.session(session)?.write_audio(
            track,
            AudioFrame {
                start_sample,
                sample_rate,
                channels,
                samples: Arc::new(buffer),
            },
        ))?;
        Ok(json!({}))
    })
}

/// Reads one opt-in named audio output into caller-owned PCM memory. Null frame means no queued audio.
///
/// # Safety
/// session_id must be a readable NUL-terminated UTF-8 string. samples must point to sample_capacity
/// writable aligned f32 values, with no concurrent access until the call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sonatry_core_read_audio(
    engine_id: u64,
    session_id: *const c_char,
    samples: *mut f32,
    sample_capacity: usize,
) -> *mut c_char {
    boundary(|| {
        if session_id.is_null()
            || samples.is_null()
            || !samples.is_aligned()
            || !(1..=2_097_152).contains(&sample_capacity)
        {
            return Err(CoreError::new(
                "invalid_audio",
                "Provide a session and 1–2097152 writable aligned samples.",
            ));
        }
        // SAFETY: the caller guarantees a readable C string for this call.
        let session_id = unsafe { CStr::from_ptr(session_id) }
            .to_str()
            .map_err(|_| CoreError::new("invalid_request", "Invalid session UTF-8."))?;
        let session = get_engine(engine_id)?.session(parse_id(session_id)?)?;
        let Some(output) = session.read_audio(sample_capacity)? else {
            return Ok(json!({"frame":null}));
        };
        let frame = output.frame;
        // SAFETY: capacity was checked before dequeue and the caller owns this writable buffer.
        unsafe {
            std::ptr::copy_nonoverlapping(frame.samples.as_ptr(), samples, frame.samples.len())
        };
        Ok(
            json!({"frame":{"name":output.name,"nodeId":output.node_id,"trackId":output.track_id,"startSample":frame.start_sample,"sampleRate":frame.sample_rate,"channels":frame.channels,"sampleCount":frame.samples.len()}}),
        )
    })
}

/// Releases exactly one string returned by a Core ABI function. Null is accepted.
///
/// # Safety
/// A non-null pointer must be an unfreed allocation returned by this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sonatry_core_free(value: *mut c_char) {
    if !value.is_null() {
        // SAFETY: the caller transfers back this library's live CString allocation.
        unsafe {
            drop(CString::from_raw(value));
        }
    }
}

fn boundary(call: impl FnOnce() -> CoreResult<Value>) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(call)).unwrap_or_else(|_| {
        Err(CoreError::new(
            "internal_error",
            "A native operation panicked.",
        ))
    });
    let value = match result {
        Ok(data) => json!({"ok":true,"data":data}),
        Err(error) => json!({"ok":false,"error":error}),
    };
    // JSON escapes interior NULs, so this cannot contain an interior C string terminator.
    CString::new(value.to_string())
        .unwrap_or_default()
        .into_raw()
}

fn get_engine(id: u64) -> CoreResult<Arc<Engine>> {
    engines()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&id)
        .cloned()
        .ok_or_else(|| CoreError::new("not_found", "Engine not found."))
}
fn parse_id(id: &str) -> CoreResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| CoreError::new("invalid_request", "Invalid session ID."))
}
fn text<'a>(value: &'a Value, key: &str) -> CoreResult<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| CoreError::new("invalid_request", format!("{key} requires a string.")))
}

async fn dispatch(value: Value) -> CoreResult<Value> {
    let op = text(&value, "op")?;
    let args = value.get("args").unwrap_or(&value);
    if op == "engine.create" {
        let config_value = args.get("config").cloned().unwrap_or_else(|| json!({}));
        let mut config: EngineConfiguration = serde_json::from_value(config_value)
            .map_err(|e| CoreError::new("invalid_configuration", e.to_string()))?;
        if config.plugins.is_empty() {
            config.plugins = serde_json::from_value(
                json!({"wav":{"type":"wav"},"pcm":{"type":"pcm"},"fixed":{"type":"fixed"}}),
            )
            .map_err(|e| CoreError::new("invalid_configuration", e.to_string()))?;
        }
        let mut registry = ModuleRegistry::default();
        registry.register(Arc::new(sonatry_audio_wav::WavFactory))?;
        registry.register(Arc::new(sonatry_audio_wav::PcmFactory))?;
        registry.register(Arc::new(sonatry_segmentation_fixed::FixedFactory))?;
        registry.register(Arc::new(sonatry_asr_whisper::WhisperFactory::default()))?;
        registry.register(Arc::new(
            sonatry_asr_whisper_transformers::WhisperTransformersFactory,
        ))?;
        registry.register(Arc::new(sonatry_asr_parakeet::ParakeetFactory::default()))?;
        registry.register(Arc::new(sonatry_asr_qwen3::Qwen3Factory::default()))?;
        registry.register(Arc::new(sonatry_asr_nemo_streaming::NemoStreamingFactory))?;
        registry.register(Arc::new(sonatry_segmentation_silero::SileroFactory))?;
        registry.register(Arc::new(sonatry_segmentation_energy::EnergyFactory))?;
        registry.register(Arc::new(sonatry_audio_meter::AudioMeterFactory))?;
        let capture = Arc::new(sonatry_audio_macos::CaptureManager::default());
        registry.register(Arc::new(sonatry_audio_macos::MacOsCaptureFactory::new(
            sonatry_audio_macos::CaptureKind::Microphone,
            capture.clone(),
        )))?;
        registry.register(Arc::new(sonatry_audio_macos::MacOsCaptureFactory::new(
            sonatry_audio_macos::CaptureKind::System,
            capture,
        )))?;
        for path in &config.module_libraries {
            if !Path::new(path).is_absolute() {
                return Err(CoreError::new(
                    "invalid_configuration",
                    "Native module libraries require explicit absolute paths.",
                ));
            }
            registry.register(sonatry_plugin_loader::load_audio_module(Path::new(path))?)?;
        }
        let engine = Engine::new(registry, config)?;
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        if id > 9_007_199_254_740_991 {
            return Err(CoreError::new(
                "handle_limit",
                "Native handle range exhausted.",
            ));
        }
        engines()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, engine);
        return Ok(json!({"engineId":id}));
    }
    if op == "audio.discover" || op == "audio.request_permission" {
        let helper = Path::new(text(args, "helperPath")?);
        let kind = match text(args, "kind")? {
            "microphone" => sonatry_audio_macos::CaptureKind::Microphone,
            "system" => sonatry_audio_macos::CaptureKind::System,
            _ => {
                return Err(CoreError::new(
                    "invalid_request",
                    "Audio kind is microphone or system.",
                ));
            }
        };
        let cancel = tokio_util::sync::CancellationToken::new();
        let result = if op == "audio.discover" {
            sonatry_audio_macos::discover_devices(helper, kind, &cancel).await?
        } else {
            sonatry_audio_macos::request_permission(helper, kind, &cancel).await?
        };
        return serde_json::to_value(result).map_err(serialization);
    }
    let engine_id = args
        .get("engineId")
        .and_then(Value::as_u64)
        .ok_or_else(|| CoreError::new("invalid_request", "engineId requires an integer."))?;
    let engine = get_engine(engine_id)?;
    match op {
        "engine.modules" => return serde_json::to_value(engine.modules()?).map_err(serialization),
        "engine.types" => {
            return serde_json::to_value(engine.module_types()).map_err(serialization);
        }
        "engine.close" => {
            engines()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&engine_id);
            engine.close().await;
            return Ok(json!({}));
        }
        "session.create" => {
            let mut request: SessionRequest = serde_json::from_value(
                args.get("request")
                    .cloned()
                    .ok_or_else(|| CoreError::new("invalid_request", "request is required."))?,
            )
            .map_err(|e| CoreError::new("invalid_request", e.to_string()))?;
            if request.profile.pipeline.is_none() {
                request.profile.pipeline = Some(default_graph(&request.profile));
            }
            return serde_json::to_value(engine.create_session(request)?.snapshot())
                .map_err(serialization);
        }
        _ => {}
    }
    let session_id = parse_id(text(args, "sessionId")?)?;
    let session = engine.session(session_id)?;
    match op {
        "session.start" => session.start()?,
        "session.stop" => session.stop().await,
        "session.cancel" => session.cancel().await,
        "session.snapshot" => {}
        "session.close" => {
            engine.close_session(session_id).await?;
            return Ok(json!({}));
        }
        "session.complete_input" => session.complete_input(text(args, "trackId")?)?,
        "session.transcript" => {
            return Ok(
                json!({"schemaVersion":1,"session":session.snapshot(),"segments":session.transcript()}),
            );
        }
        "session.events" => {
            let after = args.get("after").and_then(Value::as_u64).unwrap_or(0);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(256);
            return serde_json::to_value(
                session.events(
                    after,
                    usize::try_from(limit)
                        .map_err(|_| CoreError::new("invalid_limit", "Invalid event limit."))?,
                )?,
            )
            .map_err(serialization);
        }
        _ => {
            return Err(CoreError::new(
                "unknown_operation",
                "Unknown Core operation.",
            ));
        }
    }
    serde_json::to_value(session.snapshot()).map_err(serialization)
}

fn serialization(error: serde_json::Error) -> CoreError {
    CoreError::new("serialization_failed", error.to_string())
}

// The standard composition lives outside the provider-independent graph runtime.
fn default_graph(profile: &SessionProfile) -> PipelineDefinition {
    PipelineDefinition {
        nodes: vec![
            PipelineNode {
                id: "source".into(),
                module_id: "$source".into(),
            },
            PipelineNode {
                id: "segmenter".into(),
                module_id: profile.segmenter_id.clone(),
            },
            PipelineNode {
                id: "recognizer".into(),
                module_id: profile.recognizer_id.clone(),
            },
        ],
        connections: vec![
            PipelineConnection {
                from_node: "source".into(),
                from_port: "audio.frame".into(),
                to_node: "segmenter".into(),
                to_port: "audio.frame".into(),
            },
            PipelineConnection {
                from_node: "segmenter".into(),
                from_port: "speech.segment".into(),
                to_node: "recognizer".into(),
                to_port: "speech.segment".into(),
            },
        ],
        outputs: vec![PipelineOutput {
            node_id: "recognizer".into(),
            port: "transcript.segment".into(),
            name: "transcript".into(),
        }],
    }
}
