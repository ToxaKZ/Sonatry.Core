#include "CaptureRing.h"
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

struct SonatryCaptureRing {
    uint32_t capacity;
    _Atomic uint64_t read_index;
    _Atomic uint64_t write_index;
    _Atomic bool overflowed;
    SonatryCapturePacket packets[];
};

SonatryCaptureRing *sonatry_ring_create(uint32_t capacity) {
    if (capacity == 0 || capacity > 256) return NULL;
    SonatryCaptureRing *ring = calloc(1, sizeof(*ring) + capacity * sizeof(SonatryCapturePacket));
    if (ring) {
        ring->capacity = capacity;
        atomic_init(&ring->read_index, 0);
        atomic_init(&ring->write_index, 0);
        atomic_init(&ring->overflowed, false);
    }
    return ring;
}

void sonatry_ring_destroy(SonatryCaptureRing *ring) { free(ring); }
const uint8_t *sonatry_packet_bytes(const SonatryCapturePacket *packet) { return packet->bytes; }

bool sonatry_ring_write(SonatryCaptureRing *ring, const AudioBufferList *buffers, uint64_t host_time) {
    uint64_t index = atomic_load_explicit(&ring->write_index, memory_order_relaxed);
    if (index - atomic_load_explicit(&ring->read_index, memory_order_acquire) >= ring->capacity ||
        buffers->mNumberBuffers > SONATRY_MAX_BUFFERS) goto overflow;
    SonatryCapturePacket *packet = &ring->packets[index % ring->capacity];
    packet->host_time = host_time;
    packet->count = buffers->mNumberBuffers;
    uint32_t offset = 0;
    for (uint32_t i = 0; i < packet->count; i++) {
        const AudioBuffer *buffer = &buffers->mBuffers[i];
        if (buffer->mDataByteSize > SONATRY_MAX_AUDIO_BYTES - offset ||
            (buffer->mDataByteSize && !buffer->mData)) goto overflow;
        packet->sizes[i] = buffer->mDataByteSize;
        packet->channels[i] = buffer->mNumberChannels;
        if (buffer->mDataByteSize) memcpy(packet->bytes + offset, buffer->mData, buffer->mDataByteSize);
        offset += buffer->mDataByteSize;
    }
    atomic_store_explicit(&ring->write_index, index + 1, memory_order_release);
    return true;
overflow:
    atomic_store_explicit(&ring->overflowed, true, memory_order_release);
    return false;
}

const SonatryCapturePacket *sonatry_ring_peek(SonatryCaptureRing *ring) {
    uint64_t index = atomic_load_explicit(&ring->read_index, memory_order_relaxed);
    if (index == atomic_load_explicit(&ring->write_index, memory_order_acquire)) return NULL;
    return &ring->packets[index % ring->capacity];
}

void sonatry_ring_consume(SonatryCaptureRing *ring) {
    atomic_fetch_add_explicit(&ring->read_index, 1, memory_order_release);
}

bool sonatry_ring_overflowed(SonatryCaptureRing *ring) {
    return atomic_load_explicit(&ring->overflowed, memory_order_acquire);
}

bool sonatry_ring_self_test(void) {
    SonatryCaptureRing *ring = sonatry_ring_create(2);
    if (!ring) return false;
    float samples[] = {0.25f, -0.5f};
    AudioBufferList buffers = {.mNumberBuffers = 1, .mBuffers = {{1, sizeof(samples), samples}}};
    bool valid = sonatry_ring_write(ring, &buffers, 42) && sonatry_ring_write(ring, &buffers, 43);
    const SonatryCapturePacket *first = sonatry_ring_peek(ring);
    valid = valid && first && first->host_time == 42 && first->count == 1 &&
        first->sizes[0] == sizeof(samples) && memcmp(first->bytes, samples, sizeof(samples)) == 0;
    valid = valid && !sonatry_ring_write(ring, &buffers, 44) && sonatry_ring_overflowed(ring);
    sonatry_ring_consume(ring);
    const SonatryCapturePacket *second = sonatry_ring_peek(ring);
    valid = valid && second && second->host_time == 43;
    sonatry_ring_consume(ring);
    valid = valid && !sonatry_ring_peek(ring);
    sonatry_ring_destroy(ring);
    return valid;
}
