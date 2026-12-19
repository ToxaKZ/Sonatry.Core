# Sonatry macOS capture

CoreAudio microphone and system-audio source modules for macOS 14.2 or later.
Both tracks in a session share one native helper process and one monotonic clock.
The helper resamples to mono 16 kHz float32 frames. Sessions use independent
processes, cancellation tokens and bounded queues.

## Build the helper

The Swift/C sources in `native/` are the existing Sonatry capture helper, including
the CoreAudio process tap, ring buffers, resampling and permission handling.
Building requires Xcode Command Line Tools. Choose an output directory outside the
source tree:

```sh
./build-helper.sh /tmp/sonatry-native
```

The script builds and signs `Sonatry Capture.app`. Set `helperPath` to the printed
executable path inside that bundle. The app declares microphone and system-audio
usage descriptions. macOS controls permission prompts and their ownership.

## Register and configure

Register both factories with the same manager:

```rust
use std::sync::Arc;
use sonatry_audio_macos::{CaptureKind, CaptureManager, MacOsCaptureFactory};

let capture = Arc::new(CaptureManager::default());
registry.register(Arc::new(MacOsCaptureFactory::new(
    CaptureKind::Microphone, capture.clone(),
)))?;
registry.register(Arc::new(MacOsCaptureFactory::new(
    CaptureKind::System, capture,
)))?;
```

The module types are `macos-microphone` and `macos-system`. Each publishes
`audio.frame` with schema `audio.frame.v1`. A graph connects this port to the
selected preprocessing/segmentation modules. Processing does not depend on any
UI, ASR provider or storage backend.

Each configured instance has a JSON parameter schema:

| Setting | Meaning |
| --- | --- |
| `helperPath` | Required executable path; relative paths use the engine configuration directory |
| `inputDevice` | Microphone UID when the selected microphone track has no location |
| `loopbackDevice` | Output-device UID when the selected system track has no location |
| `queueCapacity` | Buffered 100 ms frames per track, 2–256; default 32 |

`TrackInput.location` takes precedence over the configured device UID. Use
`discover_devices` to list available devices, then pass a selected UID.
`request_permission` requests microphone access. System-audio permission has no
public preflight API; the helper reports `unknown` until capture attempts to open
the process tap, when macOS can display its prompt. Silence does not prove access.

The Core passes all selected session sources through `ModuleContext.session_sources`.
The adapter prepares microphone and system tracks together before starting the
helper. Stop sends one control command and drains captured packets and converter
tails. Cancel kills/reaps that session's helper. A full queue, missing sequence,
invalid sample or unexpected helper exit fails capture with a specific error.

## Verification

```sh
cargo test -p sonatry-audio-macos --locked
cargo clippy -p sonatry-audio-macos --all-targets --all-features --locked -- -D warnings
cargo run -p sonatry-audio-macos --example devices -- /path/to/capture-helper
```

Protocol fixtures test shared-process routing, exact sample positions, Stop tail
draining, isolated cancellation and process cleanup, gaps, overrun and bounded
messages. They never access hardware. The `devices` example performs real device
enumeration and prints counts and permission states without recording. The native
helper's `self-test` checks the ring/resampler with synthetic samples and explicitly
reports that hardware was not opened.
