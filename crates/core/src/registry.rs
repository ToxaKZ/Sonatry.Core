use crate::{ModuleDefinition, ModuleFactory};
use sonatry_types::{CoreError, CoreResult};
use std::{collections::HashMap, sync::Arc};

#[derive(Default, Clone)]
pub struct ModuleRegistry {
    factories: HashMap<String, Arc<dyn ModuleFactory>>,
}

impl ModuleRegistry {
    pub fn register(&mut self, factory: Arc<dyn ModuleFactory>) -> CoreResult<()> {
        let id = factory.definition().id;
        if id.is_empty() || self.factories.contains_key(&id) {
            return Err(CoreError::new(
                "duplicate_module",
                "Module types must have distinct nonempty IDs.",
            ));
        }
        self.factories.insert(id, factory);
        Ok(())
    }
    pub fn get(&self, id: &str) -> CoreResult<Arc<dyn ModuleFactory>> {
        self.factories.get(id).cloned().ok_or_else(|| {
            CoreError::new(
                "module_unavailable",
                format!("Module type '{id}' is not registered."),
            )
        })
    }
    pub fn definitions(&self) -> Vec<ModuleDefinition> {
        let mut items: Vec<_> = self.factories.values().map(|f| f.definition()).collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        items
    }
}
