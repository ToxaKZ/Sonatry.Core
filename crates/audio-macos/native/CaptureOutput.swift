import Foundation
import os

final class CaptureOutput: Sendable {
    private let queue = DispatchQueue(label: "com.sonatry.capture.output")
    private let slots: DispatchSemaphore
    private let failure = OSAllocatedUnfairLock<Error?>(initialState: nil)
    private let write: @Sendable (Data) throws -> Void

    init(capacity: Int, write: @escaping @Sendable (Data) throws -> Void = { try JsonOutput.write($0) }) {
        slots = DispatchSemaphore(value: capacity)
        self.write = write
    }

    func enqueue(_ message: [String: Any]) throws {
        try checkFailure()
        let data = try JsonOutput.encode(message)
        guard slots.wait(timeout: .now()) == .success else {
            throw NativeCaptureError("capture_overrun", "The capture output queue is full; the host stopped reading audio.")
        }
        queue.async { [self] in
            defer { slots.signal() }
            do {
                try checkFailure()
                try write(data)
            } catch {
                failure.withLock { $0 = error }
            }
        }
    }

    func finish() throws {
        queue.sync {}
        try checkFailure()
    }

    private func checkFailure() throws {
        if let error = failure.withLock({ $0 }) { throw error }
    }
}
