use crate::{
    AudioFrame, AudioOutput, Engine, EventBatch, ModuleContext, Payload, SessionEvent,
    SessionSnapshot, SessionSource, SessionState,
};
use chrono::Utc;
use serde_json::{Value, json};
use sonatry_types::*;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const EVENT_HISTORY: usize = 4096;
const MAX_TRANSCRIPT_SEGMENTS: usize = 100_000;

#[derive(Clone)]
pub struct Session {
    inner: Arc<SessionInner>,
}

struct SessionInner {
    engine: Weak<Engine>,
    request: SessionRequest,
    graphs: Vec<PipelineDefinition>,
    id: Uuid,
    state: Mutex<SessionData>,
    audio_drained: Arc<Notify>,
    cancellation: CancellationToken,
    stop: CancellationToken,
    finished: watch::Sender<bool>,
    inputs: Mutex<HashMap<String, mpsc::Sender<Payload>>>,
}

struct SessionData {
    snapshot: SessionSnapshot,
    events: VecDeque<SessionEvent>,
    transcript: HashMap<Uuid, TranscriptSegment>,
    started: bool,
    audio: VecDeque<AudioOutput>,
    audio_samples: usize,
    event_bytes: usize,
    transcript_bytes: usize,
}

impl Session {
    pub(crate) fn new(
        engine: Weak<Engine>,
        request: SessionRequest,
        graphs: Vec<PipelineDefinition>,
    ) -> Self {
        let id = Uuid::new_v4();
        let (finished, _) = watch::channel(false);
        let snapshot = SessionSnapshot {
            id,
            title: request.title.clone(),
            state: SessionState::Created,
            profile: request.profile.clone(),
            tracks: request.tracks.clone(),
            created_at: Utc::now().to_rfc3339(),
            finished_at: None,
            last_event_sequence: 0,
            segment_count: 0,
            failure: None,
        };
        let session = Self {
            inner: Arc::new(SessionInner {
                engine,
                request,
                graphs,
                id,
                state: Mutex::new(SessionData {
                    snapshot,
                    events: VecDeque::new(),
                    transcript: HashMap::new(),
                    started: false,
                    audio: VecDeque::new(),
                    audio_samples: 0,
                    event_bytes: 0,
                    transcript_bytes: 0,
                }),
                audio_drained: Arc::new(Notify::new()),
                cancellation: CancellationToken::new(),
                stop: CancellationToken::new(),
                finished,
                inputs: Mutex::new(HashMap::new()),
            }),
        };
        session.transition(SessionState::Created, None);
        session
    }
    pub fn id(&self) -> Uuid {
        self.inner.id
    }
    pub fn snapshot(&self) -> SessionSnapshot {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot
            .clone()
    }
    pub fn transcript(&self) -> Vec<TranscriptSegment> {
        let mut result: Vec<_> = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .transcript
            .values()
            .cloned()
            .collect();
        result.sort_by(|a, b| {
            a.start_us
                .cmp(&b.start_us)
                .then(a.track_id.cmp(&b.track_id))
                .then(a.segment_id.cmp(&b.segment_id))
        });
        result
    }
    /// Drains one opt-in audio output; an undersized buffer leaves the frame queued.
    pub fn read_audio(&self, capacity: usize) -> CoreResult<Option<AudioOutput>> {
        let mut data = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if data
            .audio
            .front()
            .is_some_and(|output| output.frame.samples.len() > capacity)
        {
            return Err(CoreError::new(
                "buffer_too_small",
                "The audio output buffer cannot hold the next frame.",
            ));
        }
        let output = data.audio.pop_front();
        if let Some(output) = &output {
            data.audio_samples -= output.frame.samples.len();
            drop(data);
            self.inner.audio_drained.notify_waiters();
        }
        Ok(output)
    }
    pub fn events(&self, after: u64, limit: usize) -> CoreResult<EventBatch> {
        if !(1..=1024).contains(&limit) {
            return Err(CoreError::new(
                "invalid_limit",
                "Event page size must be between 1 and 1024.",
            ));
        }
        let data = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let oldest = data
            .events
            .front()
            .map_or(data.snapshot.last_event_sequence + 1, |e| e.sequence);
        if after.saturating_add(1) < oldest {
            return Err(CoreError::new(
                "replay_unavailable",
                "Event history expired; read the session snapshot and transcript before reconnecting.",
            ));
        }
        if after > data.snapshot.last_event_sequence {
            return Err(CoreError::new(
                "invalid_cursor",
                "Event cursor is ahead of this session.",
            ));
        }
        Ok(EventBatch {
            events: data
                .events
                .iter()
                .filter(|e| e.sequence > after)
                .take(limit)
                .cloned()
                .collect(),
            last_sequence: data.snapshot.last_event_sequence,
            oldest_sequence: oldest,
        })
    }
    pub fn start(&self) -> CoreResult<()> {
        {
            let mut data = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if data.snapshot.state != SessionState::Created || data.started {
                return Err(CoreError::new(
                    "invalid_state",
                    "Only a created session can be started.",
                ));
            }
            tokio::runtime::Handle::try_current().map_err(|_| {
                CoreError::new(
                    "runtime_required",
                    "Start a session inside an async Tokio runtime.",
                )
            })?;
            data.started = true;
        }
        self.transition(SessionState::Starting, None);
        let session = self.clone();
        tokio::spawn(async move {
            session.run().await;
        });
        Ok(())
    }
    pub fn request_cancel(&self) {
        self.inner.cancellation.cancel();
        let created = {
            let data = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            data.snapshot.state == SessionState::Created && !data.started
        };
        if created {
            self.transition(SessionState::Canceled, None);
            self.inner.finished.send_replace(true);
        }
    }
    pub async fn cancel(&self) {
        self.request_cancel();
        self.wait().await;
    }
    pub async fn stop(&self) {
        if self.snapshot().state == SessionState::Created {
            self.request_cancel();
        } else if !self.snapshot().state.terminal() {
            self.transition(SessionState::Stopping, None);
            self.inner.stop.cancel();
            self.inner
                .inputs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }
        self.wait().await;
    }
    pub async fn wait(&self) {
        let mut finished = self.inner.finished.subscribe();
        while !*finished.borrow_and_update() {
            if finished.changed().await.is_err() {
                break;
            }
        }
    }
    pub async fn write_audio(&self, track: &str, frame: AudioFrame) -> CoreResult<()> {
        Payload::Audio(frame.clone()).validate()?;
        if frame.sample_rate != 16_000
            || frame.channels != 1
            || frame.samples.is_empty()
            || frame.samples.len() > 16_000 * 30
            || frame.samples.iter().any(|v| !v.is_finite())
        {
            return Err(CoreError::new(
                "invalid_audio",
                "Audio input requires finite 16 kHz mono f32 samples, 1–480000 per frame.",
            ));
        }
        if self.snapshot().state != SessionState::Running {
            return Err(CoreError::new(
                "invalid_state",
                "Start the session and wait for running before writing audio.",
            ));
        }
        let sender = self
            .inner
            .inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(track)
            .cloned()
            .ok_or_else(|| {
                CoreError::new(
                    "input_unavailable",
                    "This track has no open external audio input.",
                )
            })?;
        tokio::select! {
            _=self.inner.cancellation.cancelled()=>Err(CoreError::canceled()),
            result=sender.send(Payload::Audio(frame))=>result.map_err(|_|CoreError::new("input_closed","Audio input closed.")),
        }
    }
    pub fn complete_input(&self, track: &str) -> CoreResult<()> {
        self.inner
            .inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(track)
            .ok_or_else(|| {
                CoreError::new(
                    "input_unavailable",
                    "This track has no open external audio input.",
                )
            })?;
        Ok(())
    }
    fn transition(&self, state: SessionState, failure: Option<CoreError>) {
        let mut data = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if data.snapshot.state.terminal()
            || (state == SessionState::Running && data.snapshot.state == SessionState::Stopping)
        {
            return;
        }
        data.snapshot.state = state;
        data.snapshot.failure = failure.clone();
        if state.terminal() {
            data.snapshot.finished_at = Some(Utc::now().to_rfc3339());
        }
        self.publish_locked(
            &mut data,
            "session.state",
            json!({"state":state,"failure":failure}),
        );
    }
    fn publish_locked(&self, data: &mut SessionData, kind: &str, payload: Value) {
        data.snapshot.last_event_sequence += 1;
        let event = SessionEvent {
            sequence: data.snapshot.last_event_sequence,
            session_id: self.id(),
            timestamp: Utc::now().to_rfc3339(),
            r#type: kind.into(),
            payload,
        };
        data.event_bytes += event.payload.to_string().len() + 256;
        data.events.push_back(event);
        while data.events.len() > EVENT_HISTORY || data.event_bytes > 8_388_608 {
            if let Some(previous) = data.events.pop_front() {
                data.event_bytes = data
                    .event_bytes
                    .saturating_sub(previous.payload.to_string().len() + 256);
            } else {
                break;
            }
        }
    }
    fn output(
        &self,
        track_id: &str,
        graph: &PipelineDefinition,
        node: &str,
        port: &str,
        payload: &Payload,
    ) -> CoreResult<()> {
        let selected: Vec<_> = graph
            .outputs
            .iter()
            .filter(|o| o.node_id == node && o.port == port)
            .collect();
        let mut data = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Payload::Audio(frame) = payload
            && (data.audio.len().saturating_add(selected.len()) > 128
                || data
                    .audio_samples
                    .saturating_add(frame.samples.len().saturating_mul(selected.len()))
                    > 2_097_152)
        {
            return Err(CoreError::new(
                "audio_output_overrun",
                "The selected audio output queue is full; drain binary audio while processing.",
            ));
        }
        if let Payload::Speech(segment) = payload {
            self.publish_locked(&mut data,"speech.segment",json!({"segmentId":segment.id,"trackId":segment.track_id,"startUs":segment.start_us,"endUs":segment.end_us}));
        }
        for output in selected {
            if output.name == "transcript" {
                let Payload::Transcript(segment) = payload else {
                    return Err(CoreError::new(
                        "invalid_output",
                        "Transcript output received a different schema.",
                    ));
                };
                if segment.session_id != self.id()
                    || segment.track_id != track_id
                    || !self
                        .inner
                        .request
                        .tracks
                        .iter()
                        .any(|t| t.id == segment.track_id)
                    || segment.revision == 0
                    || segment.end_us <= segment.start_us
                    || segment.end_us > MAX_TIME_US
                    || segment.text.len() > 1_048_576
                {
                    return Err(CoreError::new(
                        "invalid_transcript",
                        "Transcript identifiers, times or revision are invalid.",
                    ));
                }
                if let Some(previous) = data.transcript.get(&segment.segment_id) {
                    if previous.track_id != segment.track_id {
                        return Err(CoreError::new(
                            "invalid_transcript_revision",
                            "A segment cannot change its track.",
                        ));
                    }
                    if segment.revision < previous.revision || segment == previous {
                        continue;
                    }
                    if previous.revision.checked_add(1) != Some(segment.revision) {
                        return Err(CoreError::new(
                            "invalid_transcript_revision",
                            "Transcript updates require the next consecutive revision.",
                        ));
                    }
                } else if segment.revision != 1 {
                    return Err(CoreError::new(
                        "invalid_transcript_revision",
                        "A new transcript segment must start at revision 1.",
                    ));
                } else if data.transcript.len() >= MAX_TRANSCRIPT_SEGMENTS {
                    return Err(CoreError::new(
                        "transcript_limit",
                        "Session transcript reached 100000 segments.",
                    ));
                }
                let previous_bytes = data
                    .transcript
                    .get(&segment.segment_id)
                    .map_or(0, |previous| previous.text.len());
                let next_bytes = data
                    .transcript_bytes
                    .saturating_sub(previous_bytes)
                    .saturating_add(segment.text.len());
                if next_bytes > 67_108_864 {
                    return Err(CoreError::new(
                        "transcript_limit",
                        "Session transcript text reached 64 MiB.",
                    ));
                }
                data.transcript_bytes = next_bytes;
                data.transcript.insert(segment.segment_id, segment.clone());
                data.snapshot.segment_count = data.transcript.len();
                self.publish_locked(
                    &mut data,
                    "transcript.segment",
                    serde_json::to_value(segment)
                        .map_err(|e| CoreError::new("serialization_failed", e.to_string()))?,
                );
            } else {
                if let Payload::Audio(frame) = payload {
                    data.audio_samples += frame.samples.len();
                    data.audio.push_back(AudioOutput {
                        name: output.name.clone(),
                        node_id: node.into(),
                        track_id: track_id.into(),
                        frame: frame.clone(),
                    });
                }
                let value = match payload {
                    Payload::Json(v) => v.clone(),
                    Payload::Transcript(v) => serde_json::to_value(v)
                        .map_err(|e| CoreError::new("serialization_failed", e.to_string()))?,
                    Payload::Audio(v) => {
                        json!({"startSample":v.start_sample,"sampleRate":v.sample_rate,"channels":v.channels,"sampleCount":v.samples.len()})
                    }
                    Payload::Speech(v) => {
                        json!({"segmentId":v.id,"startUs":v.start_us,"endUs":v.end_us})
                    }
                };
                self.publish_locked(&mut data,"pipeline.output",json!({"name":output.name,"nodeId":node,"port":port,"schema":payload.schema(),"value":value}));
            }
        }
        Ok(())
    }

    async fn run(&self) {
        let result = self.run_graphs().await;
        let (outcome, failure) = match result {
            Err(error) if error.code != "canceled" => (SessionState::Failed, Some(error)),
            _ if self.inner.cancellation.is_cancelled() => (SessionState::Canceled, None),
            _ => (SessionState::Completed, None),
        };
        self.inner
            .inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.transition(outcome, failure);
        self.inner.finished.send_replace(true);
    }
    async fn run_graphs(&self) -> CoreResult<()> {
        let engine = self
            .inner
            .engine
            .upgrade()
            .ok_or_else(|| CoreError::new("engine_closed", "The engine is closed."))?;
        let session_sources = Arc::new(
            self.inner
                .request
                .tracks
                .iter()
                .map(|track| {
                    Ok(SessionSource {
                        track: track.clone(),
                        instance: engine.instance(&track.source_id)?.clone(),
                    })
                })
                .collect::<CoreResult<Vec<_>>>()?,
        );
        let mut prepared = Vec::new();
        for (track, graph) in self.inner.request.tracks.iter().zip(&self.inner.graphs) {
            let mut receivers = HashMap::new();
            let mut senders = HashMap::new();
            let mut modules = HashMap::new();
            for node in &graph.nodes {
                let instance = engine.instance(&node.module_id)?;
                let factory = engine.registry.get(&instance.type_id)?;
                let definition = factory.definition();
                let module = factory.create(instance)?;
                for port in &definition.consumes {
                    let (tx, rx) = mpsc::channel(self.inner.request.profile.audio_queue_capacity);
                    senders.insert((node.id.clone(), port.name.clone()), tx);
                    receivers.insert((node.id.clone(), port.name.clone()), rx);
                }
                let external = if definition.external_input {
                    let (tx, rx) = mpsc::channel(self.inner.request.profile.audio_queue_capacity);
                    if self
                        .inner
                        .inputs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(track.id.clone(), tx)
                        .is_some()
                    {
                        return Err(CoreError::new(
                            "invalid_pipeline",
                            "A track can only have one external input module.",
                        ));
                    }
                    Some(rx)
                } else {
                    None
                };
                modules.insert(node.id.clone(), (module, definition, external));
            }
            for node in &graph.nodes {
                let (module, definition, external) = modules.remove(&node.id).ok_or_else(|| {
                    CoreError::new("invalid_pipeline", "Module was not prepared.")
                })?;
                let mut inputs = HashMap::new();
                let mut outputs: HashMap<String, Vec<mpsc::Sender<Payload>>> = HashMap::new();
                for port in definition.consumes {
                    inputs.insert(
                        port.name.clone(),
                        receivers
                            .remove(&(node.id.clone(), port.name))
                            .ok_or_else(|| {
                                CoreError::new("invalid_pipeline", "Input was not prepared.")
                            })?,
                    );
                }
                for edge in graph.connections.iter().filter(|e| e.from_node == node.id) {
                    outputs
                        .entry(edge.from_port.clone())
                        .or_default()
                        .push(senders[&(edge.to_node.clone(), edge.to_port.clone())].clone());
                }
                let session = self.clone();
                let graph = graph.clone();
                let node_id = node.id.clone();
                let track_id = track.id.clone();
                let output_schemas = definition
                    .produces
                    .iter()
                    .map(|port| (port.name.clone(), port.schema.clone()))
                    .collect();
                let context = ModuleContext {
                    output_schemas,
                    audio_drained: self.inner.audio_drained.clone(),
                    session_sources: session_sources.clone(),
                    session_id: self.id(),
                    profile: self.inner.request.profile.clone(),
                    track: track.clone(),
                    cancellation: self.inner.cancellation.clone(),
                    stop: self.inner.stop.clone(),
                    compute: engine.compute.clone(),
                    external_input: external,
                    inputs,
                    outputs,
                    sink: Arc::new(move |port, payload| {
                        session.output(&track_id, &graph, &node_id, port, payload)
                    }),
                };
                prepared.push((module, context));
            }
        }
        if self.inner.cancellation.is_cancelled() {
            return Err(CoreError::canceled());
        }
        drop(engine);
        self.transition(SessionState::Running, None);
        let mut tasks = JoinSet::new();
        for (module, context) in prepared {
            tasks.spawn(async move { module.run(context).await });
        }
        let mut first_error = None;
        while let Some(result) = tasks.join_next().await {
            let error = match result {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some(CoreError::new(
                    "module_failed",
                    "A processing module panicked.",
                )),
            };
            if let Some(error) = error {
                if first_error.is_none() && error.code != "canceled" {
                    first_error = Some(error);
                }
                self.inner.cancellation.cancel();
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}
