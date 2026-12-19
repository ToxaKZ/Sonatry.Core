# Native gain module

This standalone C example adds an `audio.frame.v1` processor without rebuilding
Core. Its descriptor owns the `gain` setting schema. Each module instance has its
own gain value; processing clips samples to `[-1, 1]` and preserves the frame
format, clock and sample count.

Build on macOS from this repository's root:

```sh
cc -std=c11 -O2 -Wall -Wextra -Werror -dynamiclib \
  -Icrates/plugin-loader/include examples/native-gain/gain.c \
  -o /tmp/libsonatry_gain.dylib
```

A Rust host loads the factory with
`sonatry_plugin_loader::load_audio_module(Path::new("/tmp/libsonatry_gain.dylib"))`
and registers it in `ModuleRegistry`. Native engine clients add that absolute path
to `EngineConfiguration.moduleLibraries`, then configure an instance:

```json
{"type":"example.gain","enabled":true,"settings":{"gain":2}}
```

Connect its `audio.frame` input/output between the source and segmentation nodes.
The settings are declared by the plugin and returned by the engine's module
catalog. No UI code or provider logic belongs in the loader.

The ABI is documented in
`crates/plugin-loader/include/sonatry_audio_plugin.h`. It accepts a single audio
frame at a time, up to 8 MiB, and preserves its size. It does not describe a VAD or
ASR provider. Rust implementations use the broader `ModuleFactory`/`Module`
contracts directly.

Native libraries are trusted executable code. Callbacks run on blocking workers;
cancellation waits for an active callback before destroying its instance. Each
instance pins the library until destruction. Reload configurations between
sessions; do not unload a library while its instances are active.

Run the loader checks with:

```sh
cargo test -p sonatry-plugin-loader
```

They compile the example independently, check its schema and processed samples,
reject incompatible descriptors and invalid outputs, and verify cancellation and
instance lifetime. The initial verification target is macOS ARM64.
