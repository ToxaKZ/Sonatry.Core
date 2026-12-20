# Sonatry.Core

[Sonatry](https://github.com/ToxaKZ/Sonatry#readme) / [Build and verify](#build-and-verify) · [Native ABI](ABI.md) · [MIT](LICENSE)

Run local speech recognition on a WAV file, stream PCM from an application or capture macOS audio. Each session owns its graph, bounded queues and transcript. Stop one session without interrupting the others.

[Try the Whisper example with a public WAV](https://github.com/ToxaKZ/Sonatry#transcribe-a-wav) · [Write a native module](examples/native-gain/README.md) · [Use Core in Unity](https://github.com/ToxaKZ/Sonatry.Unity#readme)

Version `0.2.0-alpha.1` · C ABI 1.

The `sonatry-core` Rust crate depends on contracts and concurrency primitives.
It has no dependency on storage, .NET, Node.js, a UI, or an ASR provider.
WAV/PCM/CoreAudio sources, fixed/energy/Silero segmentation, ASR
and signal metering are separate crates implementing public `ModuleFactory` and
`Module` traits. The `sonatry-core-ffi` crate supplies the standard composition
and a C ABI for [.NET](https://github.com/ToxaKZ/Sonatry.Net) and
[Node.js](https://github.com/ToxaKZ/Sonatry.Node). The [Unity worker](https://github.com/ToxaKZ/Sonatry.Unity/tree/HEAD/worker)
uses the Rust crates directly. To keep a searchable archive, add
[Sonatry.Data](https://github.com/ToxaKZ/Sonatry.Data).

## Build and verify

Install the toolchain in `rust-toolchain.toml`, CMake, and a C/C++ compiler. Building
the pinned sherpa declarations also requires libclang. On macOS, Xcode Command Line
Tools provide the compiler and libclang.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo build --release --locked -p sonatry-core-ffi
```

macOS output: `target/release/libsonatry_core.dylib`. The initial integration target
is macOS arm64. Other platforms and hardware configurations need their own tests.
Model weights are supplied by the host; they are not downloaded by this library.
Whisper uses a local GGML model. Parakeet, Silero, Qwen3 and NeMo require an explicit sherpa-onnx
**2.0.3** runtime path (`libraryPath` or `SONATRY_SHERPA_LIBRARY`) and compatible ONNX
models. The optional runtime remains dynamically loaded; the pure Core crate has
no dependency on it. GPU execution is not verified in this release.

Run the pure Rust example with a model and a PCM16 16 kHz WAV:

```sh
cargo run --release --locked -p sonatry-core-ffi --example transcribe -- /models/ggml-base.bin /audio/input.wav
```

## Additional recognizers

| Module type | Graph input | Required settings |
| --- | --- | --- |
| `qwen3-asr` | `speech.segment` | `frontendPath`, `encoderPath`, `decoderPath` and `tokenizerDirectory` from one [sherpa-onnx export](https://k2-fsa.github.io/sherpa/onnx/qwen3-asr/export.html) |
| `nemo-streaming` | `audio.frame` | `encoderPath`, `decoderPath`, `joinerPath` and `tokensPath` from a split [streaming NeMo transducer export](https://k2-fsa.github.io/sherpa/onnx/nemo/nemotron-streaming.html) |
| `whisper-transformers` | `speech.segment` | `modelDirectory` with a complete Whisper Safetensors checkpoint, tokenizer and `generation_config.json` |

Set `featureDimension` to the NeMo export's mel feature count (80 or 128).
Connect the source's 16 kHz mono `audio.frame` directly to the NeMo node in an
explicit graph and publish the node's `transcript.segment` as `transcript`.
NeMo emits text at its own speech endpoints and flushes the final text at EOF.

For `whisper-transformers`, set `SONATRY_WHISPER_TRANSFORMERS_PYTHON` to the
absolute path of a Python interpreter with PyTorch, Transformers and Safetensors.
The macOS CPU test used Python 3.14, PyTorch 2.15.0, Transformers 5.26.0 and
Safetensors 0.8.0. The worker uses local files in offline mode and loads the
checkpoint once per active track. A profile can use the checkpoint's default
language with `auto` or specify a language the checkpoint supports.

## Runtime and module contract

Register factories in a `ModuleRegistry`, configure named instances, construct an
`Engine`, create sessions, start them inside a Tokio runtime and close them explicitly.
A Rust session supplies an explicit graph; the C ABI composition can create the
standard source → segmenter → recognizer graph from a profile. A track can override
the profile graph. `$source` resolves to that track's selected source instance.
Ports declare their payload schema. Invalid edges, cycles, missing ports, malformed
payloads, non-contiguous audio and incompatible native ABIs are reported as errors.

`Stop` completes sources and processes their queued tail. `Cancel` interrupts only
its session. Native code without a cancellation hook is allowed to finish its
current bounded call before resources are destroyed. Closing an engine cancels and
drains all its sessions. Dropping its last owner requests cancellation as well.

A named `transcript` output updates the canonical transcript. Other selected outputs
produce `pipeline.output` events. Audio events contain metadata; their PCM is drained
through the separate binary API. Audio buffering is opt-in and bounded: consumers
must keep draining it during processing or receive an explicit overrun error. There
is no hidden audio recording or unbounded buffering. Event replay is bounded and
reports an expired cursor, allowing callers to rehydrate snapshot/transcript state.

See [ABI.md](ABI.md), the [C header](include/sonatry_core.h), and the standalone
[native processor example](examples/native-gain/README.md). An external trusted
processor supplies its schema and callbacks through C ABI 1 and is loaded by an
explicit absolute path without rebuilding Core. Native plugins run in the host
process and are not sandboxed. Replace their library only after closing its engine;
bindings keep the main runtime libraries loaded until process exit.

macOS device capture and permission handling are documented in
[crates/audio-macos/README.md](crates/audio-macos/README.md). Device discovery and
synthetic helper tests do not prove a real microphone or system-audio recording.
