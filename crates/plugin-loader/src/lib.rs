//! Loads trusted native audio processors through the C ABI in `include/sonatry_audio_plugin.h`.
mod abi;
mod loader;
mod native_factory;
mod native_instance;
mod native_module;
mod native_plugin;

pub use loader::load_audio_module;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[path = "../tests/support/fixture.rs"]
mod test_fixture;
