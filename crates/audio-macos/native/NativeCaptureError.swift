import Foundation

struct NativeCaptureError: Error {
    let code: String
    let message: String

    init(_ code: String, _ message: String) {
        self.code = code
        self.message = message
    }

    static func check(_ status: OSStatus, _ operation: String) throws {
        if status != noErr {
            throw NativeCaptureError(status == kAudioDevicePermissionsError ? "capture_permission_denied" : "capture_native_error",
                                     "\(operation) failed (CoreAudio status \(status)).")
        }
    }
}
