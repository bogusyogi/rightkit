#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// What a setup banner shows while a model is being downloaded or installed.
public struct ModelSetupProgress: Equatable, Sendable {
    public let isInstalling: Bool
    /// The bar: full while installing.
    public let fraction: Double
    public let percent: Int

    /// Nil when no transfer or install is under way.
    public init?(phase: ModelPhase, progress: Double) {
        guard phase == .downloading || phase == .validating else { return nil }
        isInstalling = phase == .validating
        fraction = isInstalling ? 1 : progress
        percent = Int((progress * 100).rounded())
    }
}

public extension ModelSetupController {
    var setupProgress: ModelSetupProgress? { ModelSetupProgress(phase: phase, progress: progress) }
}
#endif
