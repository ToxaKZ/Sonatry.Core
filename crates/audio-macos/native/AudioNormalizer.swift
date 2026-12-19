import AVFoundation
import CoreAudio
import Foundation

final class AudioNormalizer {
    private let trackId: String
    private let format: AVAudioFormat
    private let converter: AVAudioConverter
    private let outputFormat: AVAudioFormat
    private lazy var outputBuffer = AVAudioPCMBuffer(pcmFormat: outputFormat, frameCapacity: 32768)!
    private let originNanos: UInt64
    private var firstNanos: UInt64?
    private var inputFrames: Int64 = 0
    private var samples: [Float] = []
    private var sequence: Int64 = 0
    private var position: Int64 = 0
    private let emit: ([String: Any]) throws -> Void
    private(set) var receivedPackets = 0

    init(trackId: String, format: AVAudioFormat, origin: UInt64, emit: @escaping ([String: Any]) throws -> Void = JsonOutput.write) throws {
        self.trackId = trackId
        self.format = format
        outputFormat = AVAudioFormat(standardFormatWithSampleRate: 16000, channels: format.channelCount)!
        originNanos = AudioConvertHostTimeToNanos(origin)
        self.emit = emit
        guard let converter = AVAudioConverter(from: format, to: outputFormat) else {
            throw NativeCaptureError("capture_format_unsupported", "Cannot convert device audio to mono 16 kHz.")
        }
        self.converter = converter
        converter.sampleRateConverterQuality = AVAudioQuality.high.rawValue
        samples.reserveCapacity(4096)
    }

    func accept(_ packet: UnsafePointer<SonatryCapturePacket>) throws {
        let header = packet.pointee
        let count = Int(header.count)
        if count == 0 { return }
        let sizes = withUnsafeBytes(of: header.sizes) { Array($0.bindMemory(to: UInt32.self)) }
        let channels = withUnsafeBytes(of: header.channels) { Array($0.bindMemory(to: UInt32.self)) }
        let bytesPerFrame = Int(format.streamDescription.pointee.mBytesPerFrame)
        if bytesPerFrame == 0 || sizes[0] == 0 { return }
        let frames = Int(sizes[0]) / bytesPerFrame
        guard frames > 0, frames <= 32768,
              let input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)) else {
            throw NativeCaptureError("capture_format_unsupported", "Invalid device audio buffer size.")
        }
        input.frameLength = AVAudioFrameCount(frames)
        let buffers = UnsafeMutableAudioBufferListPointer(input.mutableAudioBufferList)
        guard count == buffers.count else { throw NativeCaptureError("capture_format_changed", "Audio device changed its channel layout.") }
        let bytes = sonatry_packet_bytes(packet)!
        var offset = 0
        for i in 0..<count {
            guard sizes[i] == buffers[i].mDataByteSize, channels[i] == buffers[i].mNumberChannels, let target = buffers[i].mData else {
                throw NativeCaptureError("capture_format_changed", "Audio device changed its buffer layout.")
            }
            memcpy(target, bytes + offset, Int(sizes[i]))
            offset += Int(sizes[i])
        }
        try accept(input, hostTime: header.host_time)
    }

    func accept(_ input: AVAudioPCMBuffer, hostTime: UInt64) throws {
        let nanos = AudioConvertHostTimeToNanos(hostTime)
        // Both sources use the origin established after device startup and OS prompts.
        if nanos < originNanos { return }
        if firstNanos == nil {
            firstNanos = nanos
            let lead = max(0, Int64((Double(nanos) - Double(originNanos)) / 1_000_000_000 * 16000))
            if lead > 160000 { throw NativeCaptureError("capture_start_timeout", "Capture device took more than ten seconds to produce audio.") }
            samples.append(contentsOf: repeatElement(Float(0), count: Int(lead)))
        } else {
            let actual = (Double(nanos) - Double(firstNanos!)) / 1_000_000_000
            let expected = Double(inputFrames) / format.sampleRate
            if abs(actual - expected) > 0.25 {
                throw NativeCaptureError("capture_discontinuity", "Capture device clock jumped or audio buffers were lost.")
            }
        }
        inputFrames += Int64(input.frameLength)
        receivedPackets += 1
        var supplied = false
        for _ in 0..<8 {
            let result = try convert { _, status in
                if supplied { status.pointee = .noDataNow; return nil }
                supplied = true
                status.pointee = .haveData
                return input
            }
            if result != .haveData { return }
        }
        throw NativeCaptureError("capture_resampling_failed", "Native conversion exceeded its bounded output budget.")
    }

    func finish() throws {
        if receivedPackets == 0 { return }
        var ended = false
        for _ in 0..<8 {
            let status = try convert { _, status in status.pointee = .endOfStream; return nil }
            if status == .endOfStream { ended = true; break }
        }
        if !ended { throw NativeCaptureError("capture_resampling_failed", "Native conversion did not drain its tail within the bounded output budget.") }
        try flush(tail: true)
    }

    @discardableResult
    private func convert(_ input: @escaping AVAudioConverterInputBlock) throws -> AVAudioConverterOutputStatus {
        let output = outputBuffer
        output.frameLength = 0
        var error: NSError?
        let status = converter.convert(to: output, error: &error, withInputFrom: input)
        if status == .error { throw NativeCaptureError("capture_resampling_failed", "Native audio conversion failed: \(error?.localizedDescription ?? "unknown error")") }
        if let data = output.floatChannelData {
            for i in 0..<Int(output.frameLength) {
                var sum: Float = 0
                for channel in 0..<Int(outputFormat.channelCount) {
                    let value = data[channel][i]
                    if !value.isFinite { throw NativeCaptureError("capture_invalid_sample", "Device produced a non-finite sample.") }
                    sum += value
                }
                samples.append(max(-1, min(1, sum / Float(outputFormat.channelCount))))
            }
        }
        try flush(tail: false)
        return status
    }

    private func flush(tail: Bool) throws {
        while samples.count >= 1600 || (tail && !samples.isEmpty) {
            let count = min(1600, samples.count)
            let data = samples.withUnsafeBufferPointer { buffer in Data(bytes: buffer.baseAddress!, count: count * MemoryLayout<Float>.size) }
            try emit(["type": "frame", "trackId": trackId, "sequence": sequence, "positionSamples": position, "samples": data.base64EncodedString()])
            samples.removeFirst(count)
            sequence += 1
            position += Int64(count)
        }
    }
}
