use std::{ffi::CString, sync::Arc};

use sonatry_core::{
    CoreError, CoreResult, Module, ModuleDefinition, ModuleFactory, PluginInstance,
};

use crate::{native_module::NativeModule, native_plugin::NativePlugin};

pub(crate) struct NativeFactory(pub Arc<NativePlugin>);

impl ModuleFactory for NativeFactory {
    fn definition(&self) -> ModuleDefinition {
        self.0.definition.clone()
    }

    fn create(&self, instance: &PluginInstance) -> CoreResult<Box<dyn Module>> {
        let settings = if instance.settings.is_null() {
            "{}".to_owned()
        } else if instance.settings.is_object() {
            instance.settings.to_string()
        } else {
            return Err(CoreError::new(
                "invalid_configuration",
                "Native processor settings must be a JSON object.",
            ));
        };
        if settings.len() > 65_536 {
            return Err(CoreError::new(
                "invalid_configuration",
                "Native processor settings exceed 64 KiB.",
            ));
        }
        let settings = CString::new(settings).map_err(|_| {
            CoreError::new(
                "invalid_configuration",
                "Native processor settings contain a null byte.",
            )
        })?;
        Ok(Box::new(NativeModule {
            plugin: self.0.clone(),
            settings,
        }))
    }
}
