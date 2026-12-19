#pragma once
#include <CoreAudio/CoreAudio.h>
#include <stdbool.h>
#include <stdint.h>

#define SONATRY_MAX_BUFFERS 32
#define SONATRY_MAX_AUDIO_BYTES 131072

typedef struct {
    uint64_t host_time;
    uint32_t count;
    uint32_t sizes[SONATRY_MAX_BUFFERS];
    uint32_t channels[SONATRY_MAX_BUFFERS];
    uint8_t bytes[SONATRY_MAX_AUDIO_BYTES];
} SonatryCapturePacket;

typedef struct SonatryCaptureRing SonatryCaptureRing;
SonatryCaptureRing *sonatry_ring_create(uint32_t capacity);
void sonatry_ring_destroy(SonatryCaptureRing *ring);
bool sonatry_ring_write(SonatryCaptureRing *ring, const AudioBufferList *buffers, uint64_t host_time);
const SonatryCapturePacket *sonatry_ring_peek(SonatryCaptureRing *ring);
void sonatry_ring_consume(SonatryCaptureRing *ring);
bool sonatry_ring_overflowed(SonatryCaptureRing *ring);
bool sonatry_ring_self_test(void);
const uint8_t *sonatry_packet_bytes(const SonatryCapturePacket *packet);
