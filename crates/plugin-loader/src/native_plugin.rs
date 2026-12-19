use std::{mem::size_of, path::Path, sync::Arc};

use libloading::Library;
use sonatry_core::{CoreError, CoreResult, ModuleDefinition};

use crate::abi::{AudioPluginV1, Create, Destroy, Process};

pub(crate) struct NativePlugin {
    _library: Library,
    pub definition: ModuleDefinition,
    pub create: Create,
    pub destroy: Destroy,
    pub process: Process,
}

impl NativePlugin {
    pub fn load(path: &Path) -> CoreResult<Arc<Self>> {
        if !path.is_absolute() || !path.is_file() {
            return Err(CoreError::new(
                "plugin_load_failed",
                "Provide an explicit absolute path to a native plugin file.",
            ));
        }
        // SAFETY: Native extensions are trusted code. The library owns the immutable ABI descriptor.
        let library = unsafe { Library::new(path) }.map_err(|_| {
            CoreError::new(
                "plugin_load_failed",
                "Cannot load the native processing library.",
            )
        })?;
        // SAFETY: This symbol has the signature documented by sonatry_audio_plugin.h.
        let descriptor = unsafe {
            let entry = library
                .get::<unsafe extern "C" fn() -> *const AudioPluginV1>(b"sonatry_audio_plugin_v1\0")
                .map_err(|_| {
                    CoreError::new(
                        "invalid_plugin_descriptor",
                        "The library does not export sonatry_audio_plugin_v1.",
                    )
                })?;
            let pointer = entry();
            if pointer.is_null() {
                return Err(CoreError::new(
                    "invalid_plugin_descriptor",
                    "The native descriptor is null.",
                ));
            }
            let prefix = pointer.cast::<u32>();
            if prefix.read() != 1 || prefix.add(1).read() < size_of::<AudioPluginV1>() as u32 {
                return Err(CoreError::new(
                    "unsupported_plugin_abi",
                    "The native processing plugin requires descriptor ABI 1.",
                ));
            }
            pointer.read()
        };
        if descriptor.descriptor_json.is_null()
            || descriptor.descriptor_json_length == 0
            || descriptor.descriptor_json_length > 65_536
        {
            return Err(CoreError::new(
                "invalid_plugin_descriptor",
                "The plugin description requires 1–65536 UTF-8 bytes.",
            ));
        }
        // SAFETY: ABI 1 owns this immutable byte range for the lifetime of the loaded library.
        let metadata = unsafe {
            std::slice::from_raw_parts(
                descriptor.descriptor_json.cast::<u8>(),
                descriptor.descriptor_json_length,
            )
        };
        let definition: ModuleDefinition = serde_json::from_slice(metadata).map_err(|_| {
            CoreError::new(
                "invalid_plugin_descriptor",
                "The plugin description is not a valid ModuleDefinition.",
            )
        })?;
        if definition.id.is_empty()
            || definition.id.len() > 128
            || definition.external_input
            || definition.consumes.len() != 1
            || definition.produces.len() != 1
            || definition.consumes[0].schema != "audio.frame.v1"
            || definition.produces[0].schema != "audio.frame.v1"
            || definition.consumes[0].name.is_empty()
            || definition.produces[0].name.is_empty()
            || definition.consumes[0].name.len() > 128
            || definition.produces[0].name.len() > 128
            || !definition.parameters.is_object()
        {
            return Err(CoreError::new(
                "invalid_plugin_descriptor",
                "ABI 1 requires one declared audio.frame.v1 input/output and a settings schema.",
            ));
        }
        let missing = || {
            CoreError::new(
                "invalid_plugin_descriptor",
                "The native plugin requires create, destroy and process callbacks.",
            )
        };
        Ok(Arc::new(Self {
            _library: library,
            definition,
            create: descriptor.create.ok_or_else(missing)?,
            destroy: descriptor.destroy.ok_or_else(missing)?,
            process: descriptor.process.ok_or_else(missing)?,
        }))
    }
}
