use crate::{
    CaptureKind, CaptureManager,
    capture_plan::{helper_path, queue_capacity},
    source::MacOsSource,
};
use serde_json::json;
use sonatry_core::{
    CoreResult, Module, ModuleDefinition, ModuleFactory, PluginInstance, PortDefinition,
};
use std::sync::Arc;

/// Registers a microphone or system source using the same engine-owned manager.
pub struct MacOsCaptureFactory {
    kind: CaptureKind,
    manager: Arc<CaptureManager>,
}

impl MacOsCaptureFactory {
    pub fn new(kind: CaptureKind, manager: Arc<CaptureManager>) -> Self {
        Self { kind, manager }
    }
}

impl ModuleFactory for MacOsCaptureFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: self.kind.type_id().into(),
            kind: "audioSource".into(),
            description: format!(
                "CoreAudio {} capture on macOS 14.2 or later.",
                self.kind.name()
            ),
            consumes: vec![],
            produces: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            external_input: false,
            parameters: json!({"type":"object","required":["helperPath"],"properties":{
                "helperPath":{"type":"string","title":"Native capture executable","format":"file","description":"Executable inside Sonatry Capture.app; relative to the engine configuration."},
                "inputDevice":{"type":"string","title":"Microphone device UID","description":"Used when the microphone track has no location; select a device from discovery."},
                "loopbackDevice":{"type":"string","title":"System output device UID","description":"Used when the system track has no location; select a device from discovery."},
                "queueCapacity":{"type":"integer","title":"Buffered frames per track","default":32,"minimum":2,"maximum":256,"description":"100 ms frames; a full queue fails capture without silently dropping audio."}
            }}),
        }
    }
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        helper_path(instance)?;
        queue_capacity(instance)?;
        Ok(Box::new(MacOsSource {
            manager: self.manager.clone(),
        }))
    }
}
