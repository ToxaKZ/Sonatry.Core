use std::{
    ffi::{CString, c_void},
    ptr::NonNull,
    sync::Arc,
};

use sonatry_core::{AudioFrame, CoreError, CoreResult};

use crate::native_plugin::NativePlugin;

pub(crate) struct NativeInstance {
    plugin: Arc<NativePlugin>,
    state: NonNull<c_void>,
}

// SAFETY: ABI 1 permits transferring a uniquely owned instance across threads, never concurrent calls.
unsafe impl Send for NativeInstance {}

impl NativeInstance {
    pub fn create(plugin: Arc<NativePlugin>, settings: CString) -> CoreResult<Self> {
        let mut error = [0_u8; 1024];
        // SAFETY: The settings and writable error buffer remain live; the plugin owns the result.
        let state =
            unsafe { (plugin.create)(settings.as_ptr(), error.as_mut_ptr().cast(), error.len()) };
        let state =
            NonNull::new(state).ok_or_else(|| plugin_error("plugin_create_failed", &error))?;
        Ok(Self { plugin, state })
    }

    pub fn process(&mut self, mut frame: AudioFrame) -> CoreResult<AudioFrame> {
        if frame.samples.is_empty()
            || frame.samples.len() > 2_097_152
            || frame.channels == 0
            || frame.channels > 8
            || !frame
                .samples
                .len()
                .is_multiple_of(usize::from(frame.channels))
            || frame.sample_rate == 0
            || frame.sample_rate > 384_000
            || frame.samples.iter().any(|sample| !sample.is_finite())
        {
            return Err(CoreError::new(
                "invalid_audio",
                "Native audio processing requires complete finite frames within 8 MiB.",
            ));
        }
        let mut output = vec![0.0_f32; frame.samples.len()];
        let mut written = 0;
        let mut error = [0_u8; 1024];
        // SAFETY: The uniquely owned state and all borrowed buffers stay live; output capacity is exact.
        let status = unsafe {
            (self.plugin.process)(
                self.state.as_ptr(),
                frame.start_sample,
                frame.sample_rate,
                frame.channels,
                frame.samples.as_ptr(),
                frame.samples.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut written,
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        if status != 0 {
            return Err(plugin_error("plugin_processing_failed", &error));
        }
        if written != output.len() || output.iter().any(|sample| !sample.is_finite()) {
            return Err(CoreError::new(
                "invalid_plugin_output",
                "The native processor must return the same number of finite samples.",
            ));
        }
        frame.samples = Arc::new(output);
        Ok(frame)
    }
}

impl Drop for NativeInstance {
    fn drop(&mut self) {
        // SAFETY: This state is uniquely owned, no call is in flight, and the Arc pins its destroy code.
        unsafe { (self.plugin.destroy)(self.state.as_ptr()) };
    }
}

fn plugin_error(code: &str, buffer: &[u8]) -> CoreError {
    let length = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    let message = std::str::from_utf8(&buffer[..length])
        .ok()
        .filter(|message| !message.is_empty())
        .unwrap_or("The native processing plugin returned an error.");
    CoreError::new(code, message)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use crate::test_fixture::TestLibrary;

    #[test]
    fn instance_pins_its_library_after_the_factory_owner_is_dropped() {
        let fixture = TestLibrary::compile(&[]);
        let plugin = NativePlugin::load(&fixture.path).unwrap();
        let lifetime = Arc::downgrade(&plugin);
        let mut instance =
            NativeInstance::create(plugin.clone(), CString::new("{\"gain\":2}").unwrap()).unwrap();
        drop(plugin);
        assert!(lifetime.upgrade().is_some());
        let frame = AudioFrame {
            start_sample: 7,
            sample_rate: 16000,
            channels: 1,
            samples: Arc::new(vec![0.25]),
        };
        assert_eq!(*instance.process(frame).unwrap().samples, [0.5]);
        drop(instance);
        assert!(lifetime.upgrade().is_none());
    }
}
