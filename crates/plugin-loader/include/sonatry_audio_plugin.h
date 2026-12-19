#ifndef SONATRY_AUDIO_PLUGIN_H
#define SONATRY_AUDIO_PLUGIN_H
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#define SONATRY_PLUGIN_EXPORT __declspec(dllexport)
#else
#define SONATRY_PLUGIN_EXPORT __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* All callbacks are synchronous and must not unwind across this ABI.
 * Instances may move between worker threads, but one instance is never used
 * concurrently. Different instances and create/destroy may run concurrently.
 * create returns a plugin-owned instance or NULL on error. destroy releases
 * that instance exactly once after its final process call has returned.
 * Inputs remain caller-owned and may not be retained. Errors must be UTF-8,
 * NUL-terminated, and fit error_capacity including the terminator.
 */
typedef void *(*sonatry_audio_create_fn)(const char *settings_json, char *error, size_t error_capacity);
typedef void (*sonatry_audio_destroy_fn)(void *instance);
typedef int32_t (*sonatry_audio_process_fn)(
    void *instance, uint64_t start_sample, uint32_t sample_rate, uint16_t channels,
    const float *input, size_t sample_count, float *output, size_t output_capacity,
    size_t *written, char *error, size_t error_capacity);

typedef struct sonatry_audio_plugin_descriptor_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    /* Immutable UTF-8 ModuleDefinition JSON; length excludes any NUL terminator. */
    const char *descriptor_json;
    size_t descriptor_json_length;
    sonatry_audio_create_fn create;
    sonatry_audio_destroy_fn destroy;
    sonatry_audio_process_fn process;
} sonatry_audio_plugin_descriptor_v1;

/* The descriptor and its JSON remain valid until the library is unloaded.
 * ABI 1 accepts one audio.frame.v1 input and one audio.frame.v1 output port.
 * process writes exactly sample_count finite f32 values, without changing the
 * frame's clock, format or sample count. Output capacity is in f32 samples.
 * Return zero on success; otherwise return nonzero and fill the error buffer.
 * A call processes at most 2097152 samples (8 MiB); callbacks must return in a
 * bounded time. Cancellation waits for an active callback before destroying it.
 */
SONATRY_PLUGIN_EXPORT const sonatry_audio_plugin_descriptor_v1 *sonatry_audio_plugin_v1(void);

#ifdef __cplusplus
}
#endif
#endif
