use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;

#[derive(Clone)]
pub struct Source;

impl ModuleFactory for Source {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "test.source".into(),
            kind: "audioSource".into(),
            description: "Known sample fixture".into(),
            consumes: vec![],
            produces: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            parameters: json!({}),
            external_input: false,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl Module for Source {
    async fn run(self: Box<Self>, context: ModuleContext) -> CoreResult<()> {
        context
            .send(
                "audio.frame",
                Payload::Audio(AudioFrame {
                    start_sample: 42,
                    sample_rate: 16000,
                    channels: 1,
                    samples: Arc::new(vec![0.25, -0.25, 0.75]),
                }),
            )
            .await
    }
}
