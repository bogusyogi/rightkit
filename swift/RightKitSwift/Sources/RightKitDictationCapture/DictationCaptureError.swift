#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitLiveActivity
import RightKitVoiceCommand

/// What a capture host throws. The host words each case with its own `LocalizedError` conformance.
public enum DictationCaptureError: Error, Equatable, Sendable {
    case refused(DictationCaptureRefusal)
    /// The start cannot carry on without the system surface.
    case surfaceUnavailable(reason: LiveActivityUnavailableReason)

    /// Bringing the app forward only helps a surface refused for not being visible.
    public var allowsForegroundContinuation: Bool {
        guard case let .surfaceUnavailable(reason) = self else { return false }
        return DictationSurfaceFailure.allowsForegroundContinuation(reason: reason.rawValue)
    }
}

extension DictationCaptureError: DictationSessionErrorClassifying {
    public var startFailure: DictationStartFailure {
        switch self {
        case .refused(.storageUnavailable): return .storageUnavailable
        case .refused(.modelRequired): return .modelRequired
        case .refused(.permissionUndetermined): return .permissionUndetermined
        default: return .other
        }
    }

    public var stopFailure: DictationStopFailure {
        self == .refused(.notRecording) ? .notRecording : .other
    }
}

extension DictationSpeechCaptureHost {
    public func error(for refusal: DictationCaptureRefusal) -> Error {
        DictationCaptureError.refused(refusal)
    }

#if canImport(ActivityKit) && os(iOS)
    /// A Live Activity that says why it could not start lets a foreground start carry on.
    public func surfaceFailure(for error: Error) -> DictationSurfaceFailure {
        DictationSurfaceFailure.classify(
            unavailableReason: (error as? LiveActivityStartError)?.unavailableReason.rawValue,
            fallback: LiveActivityUnavailableReason.unavailable,
            error: { DictationCaptureError.surfaceUnavailable(reason: $0) }
        )
    }
#endif
}
#endif
