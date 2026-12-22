#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// What a setup step offers for the model's current phase.
public enum ModelSetupStepAction: Equatable, Sendable {
    case cancel
    case retry
    case download
    case proceed
    /// Files are present but the model is not ready: preparing it again finishes setup.
    case finishPreparing
}

public extension ModelPhase {
    /// A download or a validation is running.
    var isBusy: Bool { self == .downloading || self == .validating }

    /// The files are on disk but the model has not been made ready.
    var needsFinishing: Bool { self == .downloaded || self == .installed }

    var stepAction: ModelSetupStepAction {
        switch self {
        case .downloading, .validating: return .cancel
        case .failed: return .retry
        case .missing: return .download
        case .ready: return .proceed
        case .downloaded, .installed: return .finishPreparing
        }
    }
}

public extension ModelSetupController {
    /// Starts preparing the selected model in the background, unless a download or validation is running.
    func startPreparingModelIfIdle() {
        guard !phase.isBusy else { return }
        startPreparingModel(waitForReady: false)
    }
}
#endif
