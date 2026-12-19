import CoreAudio
import Darwin
import Foundation

final class CaptureCoordinator {
    private let streams: [NativeCaptureStream]
    private var normalizers: [AudioNormalizer] = []
    private var stopRequested = false
    private var controlInput = ""

    init(arguments: [String]) throws {
        if arguments.count % 2 != 0 { throw NativeCaptureError("invalid_capture_arguments", "Capture arguments must be option/value pairs.") }
        var options: [String: String] = [:]
        for index in stride(from: 0, to: arguments.count, by: 2) {
            let key = arguments[index]
            if options.updateValue(arguments[index + 1], forKey: key) != nil { throw NativeCaptureError("invalid_capture_arguments", "Duplicate capture option.") }
        }
        let allowed = Set(["--microphone-device", "--microphone-track", "--system-device", "--system-track"])
        if !Set(options.keys).isSubset(of: allowed) { throw NativeCaptureError("invalid_capture_arguments", "Unknown capture option.") }
        var streams: [NativeCaptureStream] = []
        for kind in ["microphone", "system"] {
            if let device = options["--\(kind)-device"], let track = options["--\(kind)-track"], !track.isEmpty {
                streams.append(try NativeCaptureStream(kind: kind, uid: device, trackId: track))
            } else if options["--\(kind)-device"] != nil || options["--\(kind)-track"] != nil {
                throw NativeCaptureError("invalid_capture_arguments", "Each source requires a device and track identifier.")
            }
        }
        if streams.isEmpty { throw NativeCaptureError("invalid_capture_arguments", "Select at least one native capture source.") }
        self.streams = streams
    }

    func run() throws {
        signal(SIGPIPE, SIG_IGN)
        // 100 ms per frame. Allow eight seconds of transport stalls while continuing to drain CoreAudio.
        let output = CaptureOutput(capacity: 80 * streams.count)
        do {
            try capture(to: output)
        } catch {
            try? output.finish()
            throw error
        }
        try output.finish()
    }

    private func capture(to output: CaptureOutput) throws {
        defer { streams.forEach { $0.stop() } }
        let originalFlags = fcntl(STDIN_FILENO, F_GETFL)
        _ = fcntl(STDIN_FILENO, F_SETFL, originalFlags | O_NONBLOCK)
        defer { _ = fcntl(STDIN_FILENO, F_SETFL, originalFlags) }
        // The first tap start may display macOS's system-audio permission prompt.
        for stream in streams.sorted(by: { $0.kind == "system" && $1.kind != "system" }) { try stream.start() }
        if try !waitForDevices() {
            try JsonOutput.write(["type": "ready", "sampleRate": 16000, "channels": 1])
            return
        }
        // Permission/device startup is outside the recording timeline. Preroll is discarded
        // until both devices are delivering; subsequent tracks share this exact origin.
        let origin = AudioGetCurrentHostTime()
        normalizers = try streams.map {
            try AudioNormalizer(trackId: $0.trackId, format: $0.format, origin: origin, emit: output.enqueue)
        }
        try JsonOutput.write(["type": "ready", "sampleRate": 16000, "channels": 1])
        var lastValidation = Date.distantPast
        let started = Date()
        var lastPackets = [Date](repeating: started, count: streams.count)
        while !stopRequested {
            let now = Date()
            for index in streams.indices {
                if try drain(index) { lastPackets[index] = now }
                if now.timeIntervalSince(lastPackets[index]) > 10 {
                    throw NativeCaptureError("capture_no_audio", "No audio callbacks for ten seconds. Check permissions and the selected device, then retry.")
                }
            }
            if now.timeIntervalSince(lastValidation) > 1 {
                for stream in streams { try stream.validateDevice() }
                lastValidation = now
            }
            stopRequested = try readStopCommand()
            if !stopRequested { usleep(5000) }
        }
        // Stop producers first, then drain every captured packet and converter tail.
        streams.forEach { $0.stop() }
        for index in streams.indices { _ = try drain(index); try normalizers[index].finish() }
    }

    private func waitForDevices() throws -> Bool {
        var active = [Bool](repeating: false, count: streams.count)
        let deadline = Date().addingTimeInterval(120)
        while active.contains(false) {
            for index in streams.indices {
                let ring = streams[index].ring
                if sonatry_ring_overflowed(ring) { throw NativeCaptureError("capture_overrun", "Native ring overflowed during device startup.") }
                while let packet = sonatry_ring_peek(ring) {
                    if packet.pointee.count > 0 && packet.pointee.sizes.0 > 0 { active[index] = true }
                    sonatry_ring_consume(ring)
                }
            }
            if try readStopCommand() { return false }
            if Date() > deadline { throw NativeCaptureError("capture_start_timeout", "No audio callbacks during startup. Check macOS permissions and selected devices, then retry.") }
            if active.contains(false) { usleep(5000) }
        }
        return true
    }

    private func readStopCommand() throws -> Bool {
        var bytes = [UInt8](repeating: 0, count: 128)
        let count = Darwin.read(STDIN_FILENO, &bytes, bytes.count)
        if count == 0 { return true }
        if count < 0 {
            if errno == EAGAIN || errno == EINTR { return false }
            throw NativeCaptureError("capture_control_failed", "Capture control pipe failed.")
        }
        controlInput += String(decoding: bytes.prefix(count), as: UTF8.self)
        if controlInput.count > 256 { throw NativeCaptureError("invalid_capture_command", "Capture control message is too long.") }
        if controlInput.contains("\n") {
            if controlInput.trimmingCharacters(in: .whitespacesAndNewlines) != "stop" { throw NativeCaptureError("invalid_capture_command", "Unknown capture control command.") }
            return true
        }
        return false
    }

    @discardableResult
    private func drain(_ index: Int) throws -> Bool {
        let ring = streams[index].ring
        if sonatry_ring_overflowed(ring) { throw NativeCaptureError("capture_overrun", "Native capture ring is full; processing cannot keep up. Recording stopped without hiding lost audio.") }
        let received = normalizers[index].receivedPackets
        while let packet = sonatry_ring_peek(ring) {
            defer { sonatry_ring_consume(ring) }
            try normalizers[index].accept(packet)
        }
        return normalizers[index].receivedPackets != received
    }
}
