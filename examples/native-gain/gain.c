#include "sonatry_audio_plugin.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef SONATRY_PLUGIN_TEST_HOOKS
#include <stdatomic.h>
#include <unistd.h>
static atomic_uint processing = 0;
static atomic_uint destroyed = 0;
SONATRY_PLUGIN_EXPORT uint32_t gain_test_processing(void) { return atomic_load(&processing); }
SONATRY_PLUGIN_EXPORT uint32_t gain_test_destroyed(void) { return atomic_load(&destroyed); }
#endif

#ifndef SONATRY_PLUGIN_TEST_ABI
#define SONATRY_PLUGIN_TEST_ABI 1
#endif
#ifdef SONATRY_PLUGIN_TEST_BAD_SCHEMA
#define OUTPUT_SCHEMA "speech.segment.v1"
#else
#define OUTPUT_SCHEMA "audio.frame.v1"
#endif

static const char definition[] =
    "{\"id\":\"example.gain\",\"kind\":\"audioProcessor\","
    "\"description\":\"Native gain with clipping to [-1, 1].\","
    "\"consumes\":[{\"name\":\"audio.frame\",\"schema\":\"audio.frame.v1\"}],"
    "\"produces\":[{\"name\":\"audio.frame\",\"schema\":\"" OUTPUT_SCHEMA "\"}],"
    "\"parameters\":{\"type\":\"object\",\"additionalProperties\":false,\"properties\":{"
    "\"gain\":{\"type\":\"number\",\"default\":1,\"minimum\":0,\"maximum\":4}}},"
    "\"externalInput\":false}";

struct gain_state { float gain; };

static const char *skip_space(const char *value) {
    while (isspace((unsigned char)*value)) value++;
    return value;
}

static void error_message(char *error, size_t capacity, const char *message) {
    if (error && capacity) snprintf(error, capacity, "%s", message);
}

static void *create(const char *settings, char *error, size_t capacity) {
    double gain = 1;
    const char *position = skip_space(settings);
    if (*position++ != '{') goto invalid;
    position = skip_space(position);
    if (*position != '}') {
        if (strncmp(position, "\"gain\"", 6) != 0) goto invalid;
        position = skip_space(position + 6);
        if (*position++ != ':') goto invalid;
        char *end;
        const char *number = skip_space(position);
        gain = strtod(number, &end);
        if (end == number || !isfinite(gain) || gain < 0 || gain > 4) goto invalid;
        position = skip_space(end);
    }
    if (*position++ != '}' || *skip_space(position) != '\0') goto invalid;
    struct gain_state *state = malloc(sizeof(*state));
    if (!state) { error_message(error, capacity, "Cannot allocate gain state."); return NULL; }
    state->gain = (float)gain;
    return state;
invalid:
    error_message(error, capacity, "Settings must contain only gain, a finite number from 0 to 4.");
    return NULL;
}

static void destroy(void *instance) {
#ifdef SONATRY_PLUGIN_TEST_HOOKS
    atomic_fetch_add(&destroyed, 1);
#endif
    free(instance);
}

static int32_t process(void *instance, uint64_t start_sample, uint32_t sample_rate, uint16_t channels,
    const float *input, size_t count, float *output, size_t capacity, size_t *written,
    char *error, size_t error_capacity) {
    (void)start_sample;
    if (!instance || !input || !output || !written || !sample_rate || !channels || channels > 8 || !count
        || count > 2097152 || count % channels || capacity < count) {
        error_message(error, error_capacity, "Invalid gain audio frame.");
        return 1;
    }
#ifdef SONATRY_PLUGIN_TEST_HOOKS
    atomic_store(&processing, 1);
    usleep(150000);
#endif
    const float gain = ((struct gain_state *)instance)->gain;
    for (size_t index = 0; index < count; index++) {
        float value = input[index] * gain;
        output[index] = value > 1 ? 1 : value < -1 ? -1 : value;
    }
#ifdef SONATRY_PLUGIN_TEST_BAD_WRITTEN
    *written = capacity + 1;
#else
    *written = count;
#endif
    return 0;
}

static const sonatry_audio_plugin_descriptor_v1 descriptor = {
    SONATRY_PLUGIN_TEST_ABI, sizeof(sonatry_audio_plugin_descriptor_v1), definition, sizeof(definition) - 1,
    create, destroy, process
};

SONATRY_PLUGIN_EXPORT const sonatry_audio_plugin_descriptor_v1 *sonatry_audio_plugin_v1(void) { return &descriptor; }
