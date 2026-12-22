#if os(iOS)
@preconcurrency import AVFoundation
import Foundation

/// Category options, retry timing & route classification for dictation capture.
@MainActor
public enum RecordingAudioPolicy {
    public enum BluetoothTransport: String, Sendable {
        case none
        case hfp
        case highQuality = "high_quality"
        case bluetoothLE = "bluetooth_le"
    }

    public enum PolicyError: Error {
        case phoneMicrophoneNotSelected
        case sessionNotActivated
    }

    public struct CaptureConfiguration: Equatable, Sendable {
        public let startedInBackground: Bool

        public static let foreground = CaptureConfiguration(startedInBackground: false)
        public static let background = CaptureConfiguration(startedInBackground: true)
    }

    public static let inAppButtonRetryOffsetsMs: [UInt64] = [0, 350, 750, 1250]
    public static let systemStartRetryOffsetsMs: [UInt64] = [0, 350, 700]

    public static let firstCaptureCallbackTimeout: Duration = .milliseconds(500)
    public static let minimumProbeFrameCount = 4_000
    public static let probeFrameAccumulationTimeout: Duration = .milliseconds(400)

    public static var selfInterruptSuppressedUntil: Date?

    public static func retryOffsetsMs(inAppButton: Bool) -> [UInt64] {
        inAppButton ? inAppButtonRetryOffsetsMs : systemStartRetryOffsetsMs
    }

    public static func captureConfiguration(appActive: Bool) -> CaptureConfiguration {
        appActive ? .foreground : .background
    }

    public static func baseOptions(appActive: Bool) -> AVAudioSession.CategoryOptions {
        if appActive { return [.defaultToSpeaker, .allowBluetoothHFP] }
        return [.mixWithOthers, .duckOthers]
    }

    public static func optionNames(_ options: AVAudioSession.CategoryOptions) -> [String] {
        var names: [String] = []
        if options.contains(.defaultToSpeaker) { names.append("defaultToSpeaker") }
        if options.contains(.allowBluetoothHFP) { names.append("allowBluetoothHFP") }
        if options.contains(.allowBluetoothA2DP) { names.append("allowBluetoothA2DP") }
        if options.contains(.mixWithOthers) { names.append("mixWithOthers") }
        if options.contains(.duckOthers) { names.append("duckOthers") }
        if options.contains(.interruptSpokenAudioAndMixWithOthers) {
            names.append("interruptSpokenAudioAndMixWithOthers")
        }
        if #available(iOS 26.0, *) {
            if options.contains(.bluetoothHighQualityRecording) {
                names.append("bluetoothHighQualityRecording")
            }
        }
        return names.sorted()
    }

    public struct Plan {
        public let mode: AVAudioSession.Mode
        public let baseOptions: AVAudioSession.CategoryOptions
        public let options: [String]
        public let bluetoothInputPresent: Bool
        public let bluetoothInputPortTypes: [String]
        public let hqSupported: Bool?
        public var preferredInputSet: Bool
        public let appActive: Bool
    }

    public struct Outcome {
        public let activated: Bool
        public let routeInputs: [String]
        public let routeOutputs: [String]
        public let hqEnabled: Bool?
        public let bluetoothTransport: BluetoothTransport
        public let mixWithOthersActive: Bool
        public let duckOthersActive: Bool
        public let errorDomain: String?
        public let errorCode: Int?
    }

    public static var lastRouteReadyAt: DispatchTime?

    public static var lastAttempt: Plan?
    public static var lastOutcome: Outcome?

    public static func classifyTransport(portType: AVAudioSession.Port?, hqEnabled: Bool?) -> BluetoothTransport {
        guard let portType else { return .none }
        switch portType {
        case .bluetoothHFP:
            return hqEnabled == true ? .highQuality : .hfp
        case .bluetoothLE:
            return .bluetoothLE
        default:
            return .none
        }
    }

    public static func telemetryFields(for plan: Plan, outcome: Outcome?) -> [String: Any] {
        var fields: [String: Any] = [
            "audio_options": plan.options.joined(separator: ","),
            "audio_category": AVAudioSession.Category.playAndRecord.rawValue,
            "audio_mode": plan.mode.rawValue,
            "bluetooth_input_present": plan.bluetoothInputPresent,
            "bluetooth_input_port_types": plan.bluetoothInputPortTypes.joined(separator: ","),
            "hq_supported": plan.hqSupported ?? "unknown",
            "preferred_input_set": plan.preferredInputSet,
            "app_active": plan.appActive,
        ]
        guard let outcome else { return fields }
        fields["session_activated"] = outcome.activated
        fields["route_inputs"] = outcome.routeInputs.joined(separator: ",")
        fields["route_outputs"] = outcome.routeOutputs.joined(separator: ",")
        fields["hq_enabled"] = outcome.hqEnabled ?? "unknown"
        fields["bluetooth_transport"] = outcome.bluetoothTransport.rawValue
        fields["mix_with_others_active"] = outcome.mixWithOthersActive
        fields["duck_others_active"] = outcome.duckOthersActive
        if let domain = outcome.errorDomain { fields["error_domain"] = domain }
        if let code = outcome.errorCode { fields["error_code"] = code }
        return fields
    }
}
#endif
