#if !os(watchOS) // RightKitSpeech is iOS/macOS
import AVFoundation
import Foundation
import RightKitSpeech
import RightKitVoiceCommand

#if os(iOS)
extension DictationMicrophoneAccess {
    /// The current record permission; never prompts.
    public static var system: DictationMicrophoneAccess {
        switch AVAudioApplication.shared.recordPermission {
        case .undetermined: return .undetermined
        case .denied: return .denied
        case .granted: return .granted
        @unknown default: return .undetermined
        }
    }
}
#endif

extension DictationContinuedResult {
    public init(_ result: ContinuedProcessingRunner<Outcome>.PerformanceResult) {
        switch result {
        case .completed(let outcome): self = .completed(outcome)
        case .unavailable: self = .unavailable
        case .aborted: self = .aborted
        }
    }
}

extension DictationDecodeTelemetry {
    /// The last decode's model wait and diagnostics, consumed.
    @MainActor
    public static func takeLast(from store: SpeechRuntimeStore) async -> DictationDecodeTelemetry {
        let telemetry = await store.takeLastDecodeTelemetry()
        return DictationDecodeTelemetry(
            waitMS: telemetry.waitMS,
            fields: telemetry.diagnostics?.traceFields ?? [:]
        )
    }
}

extension DictationSpeechEngine {
    public init(_ kind: SpeechEngineKind) {
        switch kind {
        case .parakeet: self = .parakeetCoreML
        case .whisper: self = .whisperCoreML
        }
    }
}
#endif
