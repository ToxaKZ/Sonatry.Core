use crate::{ModuleDefinition, ModuleRegistry, Session};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sonatry_types::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::Semaphore;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginInstance {
    #[serde(rename = "type")]
    pub type_id: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub settings: Value,
    #[serde(skip)]
    pub base_directory: std::path::PathBuf,
}
fn enabled() -> bool {
    true
}
impl PluginInstance {
    /// Reads a numeric setting and rejects malformed supplied values.
    pub fn number(&self, key: &str, default: f64) -> CoreResult<f64> {
        match self.settings.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_f64()
                .or_else(|| value.as_str()?.parse().ok())
                .filter(|value| value.is_finite())
                .ok_or_else(|| {
                    CoreError::new(
                        "invalid_configuration",
                        format!("{key} requires a finite number."),
                    )
                }),
        }
    }
    /// Reads an integer setting, including invariant numeric strings from CLI configuration.
    pub fn integer(&self, key: &str, default: u64) -> CoreResult<u64> {
        match self.settings.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_u64()
                .or_else(|| value.as_str()?.parse().ok())
                .ok_or_else(|| {
                    CoreError::new(
                        "invalid_configuration",
                        format!("{key} requires a non-negative integer."),
                    )
                }),
        }
    }
    /// Reads a boolean setting without silently substituting invalid input.
    pub fn boolean(&self, key: &str, default: bool) -> CoreResult<bool> {
        match self.settings.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_bool()
                .or_else(|| value.as_str()?.parse().ok())
                .ok_or_else(|| {
                    CoreError::new(
                        "invalid_configuration",
                        format!("{key} requires true or false."),
                    )
                }),
        }
    }
    pub fn resolve_path(&self, key: &str) -> CoreResult<std::path::PathBuf> {
        let value = self
            .settings
            .get(key)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                CoreError::new("invalid_configuration", format!("{key} requires a path."))
            })?;
        let path = std::path::Path::new(value);
        Ok(if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.base_directory.join(path)
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfiguration {
    #[serde(default)]
    pub plugins: HashMap<String, PluginInstance>,
    #[serde(default = "concurrency")]
    pub max_concurrent_inference: usize,
    #[serde(default)]
    pub base_directory: String,
    #[serde(default)]
    pub module_libraries: Vec<String>,
}
fn concurrency() -> usize {
    1
}
impl Default for EngineConfiguration {
    fn default() -> Self {
        Self {
            plugins: HashMap::new(),
            max_concurrent_inference: 1,
            base_directory: String::new(),
            module_libraries: Vec::new(),
        }
    }
}

pub struct Engine {
    pub(crate) registry: ModuleRegistry,
    pub(crate) configuration: EngineConfiguration,
    pub(crate) compute: Arc<Semaphore>,
    sessions: Mutex<HashMap<Uuid, Session>>,
    closed: AtomicBool,
}

impl Engine {
    pub fn new(
        registry: ModuleRegistry,
        mut configuration: EngineConfiguration,
    ) -> CoreResult<Arc<Self>> {
        if !(1..=16).contains(&configuration.max_concurrent_inference) {
            return Err(CoreError::new(
                "invalid_configuration",
                "Inference concurrency must be between 1 and 16.",
            ));
        }
        let base = if configuration.base_directory.is_empty() {
            std::env::current_dir()
                .map_err(|e| CoreError::new("invalid_configuration", e.to_string()))?
        } else {
            configuration.base_directory.clone().into()
        };
        for (id, instance) in &mut configuration.plugins {
            if id.is_empty() || id.len() > 128 {
                return Err(CoreError::new(
                    "invalid_configuration",
                    "Plugin instance IDs require 1–128 characters.",
                ));
            }
            if instance.enabled {
                registry.get(&instance.type_id)?;
            }
            instance.base_directory = base.clone();
        }
        Ok(Arc::new(Self {
            registry,
            compute: Arc::new(Semaphore::new(configuration.max_concurrent_inference)),
            configuration,
            sessions: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }))
    }

    /// Returns provider-owned schemas for every registered type, including disabled or unconfigured types.
    pub fn module_types(&self) -> Vec<ModuleDefinition> {
        self.registry.definitions()
    }

    pub fn modules(&self) -> CoreResult<Vec<Value>> {
        let mut modules = Vec::new();
        for (id, instance) in &self.configuration.plugins {
            if !instance.enabled {
                continue;
            }
            let mut definition =
                serde_json::to_value(self.registry.get(&instance.type_id)?.definition())
                    .map_err(|e| CoreError::new("serialization_failed", e.to_string()))?;
            definition["id"] = id.clone().into();
            definition["typeId"] = instance.type_id.clone().into();
            modules.push(definition);
        }
        modules.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        Ok(modules)
    }

    pub fn create_session(self: &Arc<Self>, request: SessionRequest) -> CoreResult<Session> {
        self.validate_request(&request)?;
        let graphs = request
            .tracks
            .iter()
            .map(|track| self.graph(&request.profile, track))
            .collect::<CoreResult<Vec<_>>>()?;
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.closed.load(Ordering::Acquire) {
            return Err(CoreError::new("engine_closed", "The engine is closed."));
        }
        if sessions.len() >= 128 {
            return Err(CoreError::new(
                "session_limit",
                "Close completed session handles before creating more than 128 sessions.",
            ));
        }
        let session = Session::new(Arc::downgrade(self), request, graphs);
        sessions.insert(session.id(), session.clone());
        Ok(session)
    }

    pub fn session(&self, id: Uuid) -> CoreResult<Session> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&id)
            .cloned()
            .ok_or_else(|| CoreError::new("not_found", "Session not found."))
    }
    pub async fn close_session(&self, id: Uuid) -> CoreResult<()> {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id)
            .ok_or_else(|| CoreError::new("not_found", "Session not found."))?;
        session.cancel().await;
        Ok(())
    }
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let remaining = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(_, v)| v)
            .collect::<Vec<_>>();
        for session in &remaining {
            session.request_cancel();
        }
        for session in remaining {
            session.wait().await;
        }
    }

    pub(crate) fn instance(&self, id: &str) -> CoreResult<&PluginInstance> {
        self.configuration
            .plugins
            .get(id)
            .filter(|p| p.enabled)
            .ok_or_else(|| {
                CoreError::new(
                    "module_unavailable",
                    format!("Plugin instance '{id}' is disabled or unavailable."),
                )
            })
    }
    fn definition(&self, id: &str) -> CoreResult<ModuleDefinition> {
        self.registry
            .get(&self.instance(id)?.type_id)
            .map(|f| f.definition())
    }

    fn validate_request(&self, request: &SessionRequest) -> CoreResult<()> {
        if request.title.trim().is_empty()
            || request.title.len() > 1024
            || request.title.chars().count() > 256
            || request.tracks.is_empty()
            || request.tracks.len() > 8
            || request.profile.language.is_empty()
            || request.profile.language.len() > 16
            || !(1..=30).contains(&request.profile.chunk_seconds)
            || !(1..=16).contains(&request.profile.audio_queue_capacity)
        {
            return Err(CoreError::new(
                "invalid_session",
                "Provide a title, 1–8 tracks, language, chunks of 1–30 seconds and queue capacity of 1–16.",
            ));
        }
        let mut ids = HashSet::new();
        for track in &request.tracks {
            if track.offset_us > MAX_TIME_US
                || track.id.is_empty()
                || track.id.len() > 128
                || !ids.insert(&track.id)
            {
                return Err(CoreError::new(
                    "invalid_session",
                    "Track IDs must be distinct and nonempty.",
                ));
            }
        }
        Ok(())
    }

    fn graph(
        &self,
        profile: &SessionProfile,
        track: &TrackInput,
    ) -> CoreResult<PipelineDefinition> {
        let mut graph = track
            .pipeline
            .as_ref()
            .or(profile.pipeline.as_ref())
            .cloned()
            .ok_or_else(|| {
                CoreError::new(
                    "invalid_pipeline",
                    "The runtime requires an explicit processing graph.",
                )
            })?;
        if graph.nodes.is_empty() || graph.nodes.len() > 64 || graph.connections.len() > 256 {
            return Err(CoreError::new(
                "invalid_pipeline",
                "A graph requires 1–64 nodes and at most 256 connections.",
            ));
        }
        let mut nodes = HashMap::new();
        for node in &mut graph.nodes {
            if node.module_id == "$source" {
                node.module_id = track.source_id.clone();
            }
            if node.id.is_empty()
                || nodes
                    .insert(node.id.clone(), self.definition(&node.module_id)?)
                    .is_some()
            {
                return Err(CoreError::new(
                    "invalid_pipeline",
                    "Node IDs must be distinct and nonempty.",
                ));
            }
        }
        let mut incoming: HashMap<String, usize> = nodes.keys().map(|id| (id.clone(), 0)).collect();
        let mut edges: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen = HashSet::new();
        let mut connected = HashSet::new();
        for edge in &graph.connections {
            if !seen.insert((
                &edge.from_node,
                &edge.from_port,
                &edge.to_node,
                &edge.to_port,
            )) {
                return Err(CoreError::new("invalid_pipeline", "Duplicate connection."));
            }
            let from = nodes
                .get(&edge.from_node)
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown source node."))?;
            let to = nodes
                .get(&edge.to_node)
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown target node."))?;
            let output = from
                .produces
                .iter()
                .find(|p| p.name == edge.from_port)
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown output port."))?;
            let input = to
                .consumes
                .iter()
                .find(|p| p.name == edge.to_port)
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown input port."))?;
            if output.schema != input.schema {
                return Err(CoreError::new(
                    "invalid_pipeline",
                    "Connected ports have incompatible schemas.",
                ));
            }
            connected.insert((edge.to_node.clone(), edge.to_port.clone()));
            *incoming
                .get_mut(&edge.to_node)
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown target node."))? += 1;
            edges
                .entry(edge.from_node.clone())
                .or_default()
                .push(edge.to_node.clone());
        }
        for (id, definition) in &nodes {
            for port in &definition.consumes {
                if !connected.contains(&(id.clone(), port.name.clone())) {
                    return Err(CoreError::new(
                        "invalid_pipeline",
                        format!("Input {id}.{} is unconnected.", port.name),
                    ));
                }
            }
        }
        let mut ready: Vec<_> = incoming
            .iter()
            .filter(|(_, n)| **n == 0)
            .map(|(id, _)| id.clone())
            .collect();
        let mut visited = 0;
        while let Some(id) = ready.pop() {
            visited += 1;
            if let Some(next) = edges.get(&id) {
                for next in next {
                    let n = incoming.get_mut(next).ok_or_else(|| {
                        CoreError::new("invalid_pipeline", "Unknown target node.")
                    })?;
                    *n -= 1;
                    if *n == 0 {
                        ready.push(next.clone());
                    }
                }
            }
        }
        if visited != nodes.len() {
            return Err(CoreError::new(
                "invalid_pipeline",
                "Processing graphs must be acyclic.",
            ));
        }
        if graph.outputs.is_empty() {
            for node in &graph.nodes {
                for port in &nodes[&node.id].produces {
                    if port.schema == "transcript.segment.v1" {
                        graph.outputs.push(PipelineOutput {
                            node_id: node.id.clone(),
                            port: port.name.clone(),
                            name: "transcript".into(),
                        });
                    }
                }
            }
        }
        for output in &graph.outputs {
            let port = nodes
                .get(&output.node_id)
                .and_then(|d| d.produces.iter().find(|p| p.name == output.port))
                .ok_or_else(|| CoreError::new("invalid_pipeline", "Unknown named output."))?;
            if output.name.is_empty()
                || (output.name == "transcript" && port.schema != "transcript.segment.v1")
            {
                return Err(CoreError::new(
                    "invalid_pipeline",
                    "The transcript output requires transcript.segment.v1.",
                ));
            }
        }
        Ok(graph)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        for session in self
            .sessions
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
        {
            session.request_cancel();
        }
    }
}
