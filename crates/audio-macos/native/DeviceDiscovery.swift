import CoreAudio
import Foundation

enum DeviceDiscovery {
    static func list(_ kind: String) throws -> [[String: Any]] {
        let scope = kind == "microphone" ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput
        let selector = kind == "microphone" ? kAudioHardwarePropertyDefaultInputDevice : kAudioHardwarePropertyDefaultOutputDevice
        let defaultDevice = try CoreAudioProperties.value(AudioObjectID(kAudioObjectSystemObject), selector, AudioDeviceID(0))
        var results: [[String: Any]] = []
        for device in try CoreAudioProperties.devices() where try CoreAudioProperties.channels(device, scope) > 0 {
            let alive = try CoreAudioProperties.value(device, kAudioDevicePropertyDeviceIsAlive, UInt32(0))
            if alive == 0 { continue }
            results.append(["id": try CoreAudioProperties.string(device, kAudioDevicePropertyDeviceUID),
                            "name": try CoreAudioProperties.string(device, kAudioObjectPropertyName),
                            "isDefault": device == defaultDevice])
        }
        return results.sorted { ($0["name"] as! String) < ($1["name"] as! String) }
    }
}
