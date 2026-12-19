use crate::{ModuleContext, PluginInstance};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sonatry_types::CoreResult;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortDefinition {
    pub name: String,
    pub schema: String,
}

impl PortDefinition {
    pub fn new(name: &str, schema: &str) -> Self {
        Self {
            name: name.into(),
            schema: schema.into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDefinition {
    pub id: String,
    pub kind: String,
    pub description: String,
    pub consumes: Vec<PortDefinition>,
    pub produces: Vec<PortDefinition>,
    pub parameters: Value,
    #[serde(default)]
    pub external_input: bool,
}

#[async_trait]
pub trait Module: Send {
    async fn run(self: Box<Self>, context: ModuleContext) -> CoreResult<()>;
}

pub trait ModuleFactory: Send + Sync {
    fn definition(&self) -> ModuleDefinition;
    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>>;
}
