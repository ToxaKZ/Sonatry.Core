#ifndef SONATRY_CORE_H
#define SONATRY_CORE_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* ABI 1. UTF-8, NUL-terminated strings; caller retains all input buffers.
 * Every returned char* belongs to Core and must be freed exactly once here.
 * Functions may be called from multiple host threads. Keep the library loaded
 * until process exit; close engines/sessions to drain work and release models. */
uint32_t sonatry_core_abi_version(void);
char *sonatry_core_call(const char *request_json);
void sonatry_core_free(char *response_json);
char *sonatry_core_write_audio(uint64_t engine_id, const char *session_id,
    const char *track_id, uint64_t start_sample, uint32_t sample_rate,
    uint16_t channels, const float *samples, size_t sample_count);
/* Pop one explicitly selected named audio output. data.frame=null means empty.
 * buffer_too_small leaves the queued frame untouched. Capacity is in samples. */
char *sonatry_core_read_audio(uint64_t engine_id, const char *session_id,
    float *samples, size_t sample_capacity);
#ifdef __cplusplus
}
#endif
#endif
