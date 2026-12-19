import AVFoundation
import Foundation

enum CapturePermissions {
    static func status(_ kind: String) -> [String: Any] {
        if kind == "system" {
            return ["state": "unknown", "canRequest": false,
                    "message": "macOS asks for system audio access when capture starts. CoreAudio has no public permission preflight API; silence alone cannot prove access. If denied, enable Sonatry Capture or its launching app in System Settings > Privacy & Security > Screen & System Audio Recording."]
        }
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: return ["state": "granted", "canRequest": false, "message": "Microphone access is granted."]
        case .notDetermined: return ["state": "notDetermined", "canRequest": true, "message": "Allow microphone access in the macOS prompt."]
        case .denied: return ["state": "denied", "canRequest": false, "message": "Enable microphone access for Sonatry Capture or its launching app in System Settings > Privacy & Security > Microphone, then retry."]
        case .restricted: return ["state": "restricted", "canRequest": false, "message": "macOS policy restricts microphone access."]
        @unknown default: return ["state": "unknown", "canRequest": false, "message": "Microphone permission status is unknown."]
        }
    }

    static func requestMicrophone() async -> Bool {
        await AVCaptureDevice.requestAccess(for: .audio)
    }
}
