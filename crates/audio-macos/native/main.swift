import AVFoundation
import CoreAudio
import Foundation

Task {
    do {
        let args = Array(CommandLine.arguments.dropFirst())
        switch args.first {
        case "devices", "permission":
            guard args.count == 2, args[1] == "microphone" || args[1] == "system" else {
                throw NativeCaptureError("invalid_capture_arguments", "Use devices/permission microphone/system.")
            }
            if args[0] == "permission" && args[1] == "microphone" { _ = await CapturePermissions.requestMicrophone() }
            try JsonOutput.write(["devices": args[0] == "devices" ? try DeviceDiscovery.list(args[1]) : [],
                                  "permission": CapturePermissions.status(args[1])])
        case "capture":
            if args.contains("--microphone-device"), !((CapturePermissions.status("microphone")["state"] as? String) == "granted") {
                if !(await CapturePermissions.requestMicrophone()) {
                    throw NativeCaptureError("capture_permission_denied", CapturePermissions.status("microphone")["message"] as! String)
                }
            }
            let capture = try CaptureCoordinator(arguments: Array(args.dropFirst()))
            try capture.run()
        case "self-test":
            try NativeCaptureSelfTest.run()
        default:
            throw NativeCaptureError("invalid_capture_arguments", "Use devices, permission, capture or self-test.")
        }
        exit(0)
    } catch { JsonOutput.fail(error) }
}
dispatchMain()
