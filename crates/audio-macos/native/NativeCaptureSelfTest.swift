import AVFoundation
import CoreAudio
import Foundation
import os

enum NativeCaptureSelfTest {
    static func run() throws {
        guard sonatry_ring_self_test() else { throw NativeCaptureError("capture_self_test_failed", "Bounded native ring self-test failed.") }
        try testOutputQueue()
        let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2)!
        let origin = AudioGetCurrentHostTime()
        var reports: [[String: Any]] = []
        for (track, delay) in [("microphone", 0.0), ("system", 0.02)] {
            var total: Int64 = 0
            var expectedSequence: Int64 = 0
            var peak: Float = 0
            let normalizer = try AudioNormalizer(trackId: track, format: format, origin: origin) { message in
                guard message["trackId"] as? String == track,
                      message["sequence"] as? Int64 == expectedSequence,
                      message["positionSamples"] as? Int64 == total,
                      let encoded = message["samples"] as? String, let bytes = Data(base64Encoded: encoded) else {
                    throw NativeCaptureError("capture_self_test_failed", "Native frame sequence/timeline failed.")
                }
                bytes.withUnsafeBytes { raw in
                    for sample in raw.bindMemory(to: Float.self) { peak = max(peak, abs(sample)) }
                }
                total += Int64(bytes.count / 4)
                expectedSequence += 1
            }
            for block in 0..<100 {
                let input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
                input.frameLength = 480
                for index in 0..<480 {
                    let phase = 2 * Double.pi * 440 * Double(block * 480 + index) / 48000
                    input.floatChannelData![0][index] = Float(sin(phase) * 0.4)
                    input.floatChannelData![1][index] = Float(sin(phase) * 0.2)
                }
                try normalizer.accept(input, hostTime: origin + AVAudioTime.hostTime(forSeconds: Double(block) / 100 + delay))
            }
            try normalizer.finish()
            let expected = Int64(16000 + delay * 16000)
            guard abs(total - expected) <= 2, peak > 0.29, peak < 0.31 else {
                throw NativeCaptureError("capture_self_test_failed", "Mono 16 kHz conversion count/amplitude failed: \(total) vs \(expected), peak \(peak).")
            }
            reports.append(["trackId": track, "samples": total, "peak": peak])
        }
        try JsonOutput.write(["selfTest": "passed", "sampleRate": 16000, "channels": 1, "tracks": reports,
                              "hardwareOpened": false, "permissionsRequested": false])
    }

    private static func testOutputQueue() throws {
        let resumeWriter = DispatchSemaphore(value: 0)
        let received = OSAllocatedUnfairLock<[Int]>(initialState: [])
        let output = CaptureOutput(capacity: 2) { data in
            guard let message = try JSONSerialization.jsonObject(with: data) as? [String: Int],
                  let sequence = message["sequence"] else {
                throw NativeCaptureError("capture_self_test_failed", "Capture output encoded an invalid message.")
            }
            if sequence == 0, resumeWriter.wait(timeout: .now() + 5) == .timedOut {
                throw NativeCaptureError("capture_self_test_failed", "Capture output writer could not resume.")
            }
            received.withLock { $0.append(sequence) }
        }
        try output.enqueue(["sequence": 0])
        try output.enqueue(["sequence": 1])
        do {
            try output.enqueue(["sequence": 2])
            throw NativeCaptureError("capture_self_test_failed", "Capture output exceeded its capacity.")
        } catch let error as NativeCaptureError where error.code == "capture_overrun" {
            resumeWriter.signal()
        }
        try output.finish()
        guard received.withLock({ $0 }) == [0, 1] else {
            throw NativeCaptureError("capture_self_test_failed", "Capture output lost or reordered pending audio.")
        }
    }
}
