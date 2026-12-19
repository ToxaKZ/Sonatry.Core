use std::{path::Path, sync::Arc};

use sonatry_core::{CoreResult, ModuleFactory};

use crate::{native_factory::NativeFactory, native_plugin::NativePlugin};

/// Loads a trusted native audio processor from an explicit absolute library path.
///
/// The plugin's own ModuleDefinition supplies its type, ports and settings schema.
/// Instances keep the library loaded until their final callback and destruction.
/// Native callbacks run on blocking workers; cancellation waits for an active call.
///
/// # Errors
/// Returns an error for missing libraries, incompatible ABI versions, malformed
/// metadata or unsupported ports. Loading runs native code and is not a sandbox.
pub fn load_audio_module(path: &Path) -> CoreResult<Arc<dyn ModuleFactory>> {
    Ok(Arc::new(NativeFactory(NativePlugin::load(path)?)))
}
