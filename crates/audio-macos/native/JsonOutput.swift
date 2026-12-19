import Darwin
import Foundation

enum JsonOutput {
    static func write(_ value: [String: Any]) throws {
        try write(encode(value))
    }

    static func encode(_ value: [String: Any]) throws -> Data {
        var data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        data.append(0x0a)
        return data
    }

    static func write(_ data: Data) throws {
        try data.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let count = Darwin.write(STDOUT_FILENO, bytes.baseAddress! + sent, bytes.count - sent)
                if count == -1 && errno == EINTR { continue }
                guard count > 0 else {
                    throw NativeCaptureError("capture_output_failed", "The capture output reader disconnected.")
                }
                sent += count
            }
        }
    }

    static func fail(_ error: Error) -> Never {
        let failure = error as? NativeCaptureError ?? NativeCaptureError("capture_native_error", error.localizedDescription)
        try? write(["type": "error", "code": failure.code, "message": failure.message])
        exit(failure.code == "capture_overrun" ? 76 : 1)
    }
}
