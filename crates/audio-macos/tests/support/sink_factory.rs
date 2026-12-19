use super::sink::Sink;
use sonatry_core::*;

pub struct SinkFactory {
    pub delay: u64,
}

impl ModuleFactory for SinkFactory {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "fixture-sink".into(),
            kind: "test".into(),
            description: "Synthetic protocol test observer".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new("observed", "json.v1")],
            parameters: serde_json::json!({}),
            external_input: false,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(Sink { delay: self.delay }))
    }
}
