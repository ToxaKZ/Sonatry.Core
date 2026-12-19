import AVFoundation
import CoreAudio
import Foundation

final class NativeCaptureStream {
    let kind: String
    let trackId: String
    let ring: OpaquePointer
    let format: AVAudioFormat
    let physicalDevice: AudioDeviceID
    private var device: AudioDeviceID
    private var tap: AudioObjectID = 0
    private var ioProc: AudioDeviceIOProcID?
    private var started = false
    private var aggregate = false

    init(kind: String, uid: String, trackId: String) throws {
        self.kind = kind
        self.trackId = trackId
        physicalDevice = try CoreAudioProperties.device(uid: uid, scope: kind == "microphone" ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput)
        device = physicalDevice
        guard let ring = sonatry_ring_create(64) else { throw NativeCaptureError("capture_allocation_failed", "Cannot allocate bounded capture ring.") }
        self.ring = ring
        var asbd: AudioStreamBasicDescription
        do {
            if kind == "system" {
                let description = CATapDescription()
                description.name = "Sonatry system audio"
                description.isPrivate = true
                description.isExclusive = true
                description.isMixdown = true
                description.isMono = true
                description.deviceUID = uid
                description.stream = 0
                description.muteBehavior = .unmuted
                try NativeCaptureError.check(AudioHardwareCreateProcessTap(description, &tap), "Create system audio tap")
                asbd = try CoreAudioProperties.value(tap, kAudioTapPropertyFormat, AudioStreamBasicDescription())
                let tapUID = try CoreAudioProperties.string(tap, kAudioTapPropertyUID)
                let specification: [String: Any] = [
                    kAudioAggregateDeviceNameKey: "Sonatry Capture",
                    kAudioAggregateDeviceUIDKey: "com.sonatry.capture.\(UUID().uuidString)",
                    kAudioAggregateDeviceIsPrivateKey: true,
                    kAudioAggregateDeviceIsStackedKey: false,
                    kAudioAggregateDeviceTapAutoStartKey: true,
                    // Tap-only input avoids capturing the output device a second time.
                    kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: tapUID, kAudioSubTapDriftCompensationKey: true]]
                ]
                try NativeCaptureError.check(AudioHardwareCreateAggregateDevice(specification as CFDictionary, &device), "Create private tap aggregate")
                aggregate = true
            } else {
                asbd = try CoreAudioProperties.value(device, kAudioDevicePropertyStreamFormat, AudioStreamBasicDescription(), scope: kAudioObjectPropertyScopeInput)
            }
            guard let format = AVAudioFormat(streamDescription: &asbd), format.sampleRate >= 8000, format.sampleRate <= 384000,
                  format.channelCount > 0, format.channelCount <= 32, asbd.mFormatID == kAudioFormatLinearPCM else {
                throw NativeCaptureError("capture_format_unsupported", "Selected device does not provide supported PCM audio.")
            }
            self.format = format
        } catch {
            if aggregate { AudioHardwareDestroyAggregateDevice(device) }
            if tap != 0 { AudioHardwareDestroyProcessTap(tap) }
            sonatry_ring_destroy(ring)
            throw error
        }
    }

    func start() throws {
        let ring = self.ring
        try NativeCaptureError.check(AudioDeviceCreateIOProcIDWithBlock(&ioProc, device, nil) { now, buffers, inputTime, output, _ in
            let time = inputTime.pointee.mFlags.contains(.hostTimeValid) ? inputTime.pointee.mHostTime : now.pointee.mHostTime
            if buffers.pointee.mNumberBuffers > 0 { _ = sonatry_ring_write(ring, buffers, time) }
            for buffer in UnsafeMutableAudioBufferListPointer(output) {
                if let data = buffer.mData { memset(data, 0, Int(buffer.mDataByteSize)) }
            }
        }, "Create capture IO callback")
        try NativeCaptureError.check(AudioDeviceStart(device, ioProc), "Start audio capture")
        started = true
    }

    func stop() {
        if started { AudioDeviceStop(device, ioProc); started = false }
        if let ioProc { AudioDeviceDestroyIOProcID(device, ioProc); self.ioProc = nil }
    }

    func validateDevice() throws {
        let alive = try CoreAudioProperties.value(physicalDevice, kAudioDevicePropertyDeviceIsAlive, UInt32(0))
        if alive == 0 { throw NativeCaptureError("capture_device_lost", "Selected capture device disconnected.") }
        let current = kind == "microphone"
            ? try CoreAudioProperties.value(device, kAudioDevicePropertyStreamFormat, AudioStreamBasicDescription(), scope: kAudioObjectPropertyScopeInput)
            : try CoreAudioProperties.value(tap, kAudioTapPropertyFormat, AudioStreamBasicDescription())
        let previous = format.streamDescription.pointee
        if current.mSampleRate != previous.mSampleRate || current.mFormatFlags != previous.mFormatFlags ||
            current.mChannelsPerFrame != previous.mChannelsPerFrame || current.mBytesPerFrame != previous.mBytesPerFrame {
            throw NativeCaptureError("capture_format_changed", "Capture device changed format. Stop and select the device again.")
        }
    }

    deinit {
        stop()
        if aggregate { AudioHardwareDestroyAggregateDevice(device) }
        if tap != 0 { AudioHardwareDestroyProcessTap(tap) }
        sonatry_ring_destroy(ring)
    }
}
