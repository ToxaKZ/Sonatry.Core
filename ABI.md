# Core C ABI 1

Version `0.2.0-alpha.1`. Include `include/sonatry_core.h`. Pass UTF-8 JSON:

```json
{"op":"engine.create","args":{"config":{"plugins":{"wav":{"type":"wav"},"fixed":{"type":"fixed"},"asr":{"type":"whisper","settings":{"modelPath":"/models/ggml-base.bin","threads":4}}}}}}
```

Every call returns an owned NUL-terminated JSON string. The envelope is
`{"ok":true,"data":...}` or `{"ok":false,"error":{"code":"...","message":"..."}}`.
Free each response with `sonatry_core_free`. Never free it with a host allocator.
Handles are positive integers within JavaScript's safe integer range. IDs are UUIDs.
JSON requests are limited to 4 MiB. Invalid pointers cannot be checked: callers must
provide readable/writable aligned buffers of the declared length for each call.

| Operation | Arguments / data |
| --- | --- |
| `engine.create` | `config` → `{engineId}`. Instances have `type`, `enabled` and provider-owned `settings`. Optional `baseDirectory`, `maxConcurrentInference` (1–16), `moduleLibraries` (absolute paths). |
| `engine.types` | `engineId` → array of registered type definitions, ports and JSON settings schemas. Includes disabled/unconfigured types. |
| `engine.modules` | `engineId` → array of enabled configured instances. |
| `engine.close` | `engineId` → `{}` after cancelling/draining sessions and releasing models. |
| `session.create` | `engineId,request` → created snapshot; does not start. |
| `session.start` | `engineId,sessionId` → snapshot. Wait for `running` before binary input. |
| `session.stop`, `session.cancel` | `engineId,sessionId` → terminal snapshot after draining. |
| `session.complete_input` | `engineId,sessionId,trackId` → snapshot. Closes an external PCM input and flushes its tail. |
| `session.snapshot` | `engineId,sessionId` → snapshot. |
| `session.transcript` | `engineId,sessionId` → `{schemaVersion:1,session,segments}`. |
| `session.events` | `engineId,sessionId,after?,limit?` → `{events,lastSequence,oldestSequence}`. Limit 1–1024. |
| `session.close` | `engineId,sessionId` → `{}` after cancelling/draining and removing its handle. |
| `audio.discover`, `audio.request_permission` | `helperPath,kind` (`microphone`/`system`) → device list and permission status. No recording during discovery. |

A request contains `title`, `profile` and 1–8 `tracks`. Profile fields: `id`,
`recognizerId`, `segmenterId` (default `fixed`), `language` (default `auto`),
`chunkSeconds` (integer 1–30), `audioQueueCapacity` (1–16), optional `pipeline`.
A track has `id`, `sourceId`, optional `location`, `offsetUs` and `pipeline` override.
A graph contains `nodes:[{id,moduleId}]`, `connections:[{fromNode,fromPort,toNode,toPort}]`
and `outputs:[{nodeId,port,name}]`. `transcript` requires `transcript.segment.v1`.
The standard composition supplies a graph when profile.pipeline is omitted. An
explicit graph without Outputs selects transcript-producing ports for compatibility.

Snapshots contain `id,title,state,profile,tracks,createdAt,finishedAt,lastEventSequence,
segmentCount,failure`. States: `created,starting,running,stopping,completed,canceled,failed`.
Events contain `sequence,type,sessionId,timestamp,payload`. Expired replay returns
`replay_unavailable`; re-read snapshot/transcript, then resume from its sequence.
The history holds at most 4096 events or 8 MiB. Transcript storage holds at most
100000 current segments or 64 MiB of text; persisting results belongs to Data/host.

Segments contain `segmentId,sessionId,trackId,startUs,endUs,text,language,speakerId,
revision,isFinal`. Times are nonnegative microseconds at most 9007199254740991 (exactly representable in JSON/JavaScript),
with positive duration. Revisions range from 1 to 2147483647 and increase by exactly one for each update. Identical retries are idempotent.

## Binary audio

`sonatry_core_write_audio` accepts 1–480000 finite f32 samples, 16 kHz mono, and a
contiguous track-relative `startSample`. It copies caller memory and respects the
bounded input queue. Do not call blocking native functions on a UI or JS event loop.
`session.complete_input` closes the PCM source; `Stop` drains accepted queued input.

Select a named `audio.frame` graph output to retain PCM, for example
`{nodeId:"source",port:"audio.frame",name:"archive.audio"}`. Call
`sonatry_core_read_audio(engineId,sessionId,samples,sampleCapacity)` repeatedly. It
returns `{frame:null}` if empty, or `{frame:{name,nodeId,trackId,startSample,sampleRate,
channels,sampleCount}}`, with PCM copied into the caller's buffer. Capacity is in
f32 samples, at most 2097152. `buffer_too_small` leaves the next frame queued.

The selected output queue holds at most 128 frames and 8 MiB per session. A slow
consumer receives `audio_output_overrun`; samples are not silently dropped. Frames
remain readable after completion until the session closes. No audio is queued when
the graph does not select an audio output. Track offset is separate from startSample.

## Ownership and threading

JSON calls may run concurrently from host threads. The library owns its Tokio runtime
and handles; the caller owns input strings and binary buffers. Finish one binary
write/read before reusing its buffer. Closing a session/engine synchronizes with its
processing work. .NET/Node bindings keep runtime libraries pinned for process life
because native dependencies can own process-wide workers. Handles/models are still
released by explicit close. Panics are converted to an error at the JSON boundary;
invalid foreign pointers or a crashing native plugin cannot be recovered safely.
