import CoreAudio
import Foundation

enum CoreAudioProperties {
    static func address(_ selector: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    static func value<T>(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector, _ initial: T,
                         scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) throws -> T {
        var property = address(selector, scope)
        var result = initial
        var size = UInt32(MemoryLayout<T>.size)
        try withUnsafeMutablePointer(to: &result) { pointer in
            try NativeCaptureError.check(AudioObjectGetPropertyData(object, &property, 0, nil, &size, UnsafeMutableRawPointer(pointer)), "Read audio property")
        }
        return result
    }

    static func string(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) throws -> String {
        var property = address(selector)
        var result: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        try withUnsafeMutablePointer(to: &result) { pointer in
            try NativeCaptureError.check(AudioObjectGetPropertyData(object, &property, 0, nil, &size, pointer), "Read audio name/UID")
        }
        guard let result else { throw NativeCaptureError("capture_device_lost", "Audio device has no identifier/name.") }
        return result.takeRetainedValue() as String
    }

    static func devices() throws -> [AudioDeviceID] {
        var property = address(kAudioHardwarePropertyDevices)
        var size: UInt32 = 0
        try NativeCaptureError.check(AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &property, 0, nil, &size), "List audio devices")
        var devices = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
        try devices.withUnsafeMutableBytes { bytes in
            try NativeCaptureError.check(AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &property, 0, nil, &size, bytes.baseAddress!), "Read audio devices")
        }
        return devices
    }

    static func channels(_ device: AudioDeviceID, _ scope: AudioObjectPropertyScope) throws -> Int {
        var property = address(kAudioDevicePropertyStreamConfiguration, scope)
        var size: UInt32 = 0
        try NativeCaptureError.check(AudioObjectGetPropertyDataSize(device, &property, 0, nil, &size), "Read channel configuration size")
        let memory = UnsafeMutableRawPointer.allocate(byteCount: max(Int(size), MemoryLayout<AudioBufferList>.size), alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { memory.deallocate() }
        try NativeCaptureError.check(AudioObjectGetPropertyData(device, &property, 0, nil, &size, memory), "Read channel configuration")
        return UnsafeMutableAudioBufferListPointer(memory.assumingMemoryBound(to: AudioBufferList.self)).reduce(0) { $0 + Int($1.mNumberChannels) }
    }

    static func device(uid: String, scope: AudioObjectPropertyScope) throws -> AudioDeviceID {
        for device in try devices() where try channels(device, scope) > 0 {
            if try string(device, kAudioDevicePropertyDeviceUID) == uid { return device }
        }
        throw NativeCaptureError("capture_device_lost", "Selected audio device is no longer available.")
    }
}
