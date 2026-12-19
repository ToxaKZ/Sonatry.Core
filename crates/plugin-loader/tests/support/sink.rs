use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use sonatry_core::*;

#[derive(Clone, Default)]
pub struct Sink(pub Arc<Mutex<Vec<f32>>>);

impl ModuleFactory for Sink {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: "test.sink".into(),
            kind: "probe".into(),
            description: "Collect sample fixture".into(),
            consumes: vec![PortDefinition::new("audio.frame", "audio.frame.v1")],
            produces: vec![PortDefinition::new("probe", "json.v1")],
            parameters: json!({}),
            external_input: false,
        }
    }
    fn create(&self, _: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl Module for Sink {
    async fn run(self: Box<Self>, mut context: ModuleContext) -> CoreResult<()> {
        while let Some(payload) = context.receive("audio.frame").await? {
            let Payload::Audio(frame) = payload else {
                panic!("wrong test payload")
            };
            assert_eq!(
                (frame.start_sample, frame.sample_rate, frame.channels),
                (42, 16000, 1)
            );
            self.0.lock().unwrap().extend_from_slice(&frame.samples);
            context
                .send(
                    "probe",
                    Payload::Json(json!({ "sampleCount": frame.samples.len() })),
                )
                .await?;
        }
        Ok(())
    }
}
