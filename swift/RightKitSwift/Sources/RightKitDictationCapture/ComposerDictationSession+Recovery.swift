/// What a failed dictation offers: the one thing that can fix it.
public enum ComposerDictationRecovery: Equatable, Sendable {
    case openSettings
    case downloadModel
    case retry

    /// Nil while nothing failed. A refused microphone comes before a missing model.
    public init?(hasError: Bool, needsMicrophoneSettings: Bool, needsModelDownload: Bool) {
        guard hasError else { return nil }
        if needsMicrophoneSettings {
            self = .openSettings
        } else {
            self = needsModelDownload ? .downloadModel : .retry
        }
    }
}

#if os(iOS)
extension ComposerDictationSession {
    public var recovery: ComposerDictationRecovery? {
        ComposerDictationRecovery(
            hasError: error != nil,
            needsMicrophoneSettings: needsMicrophoneSettings,
            needsModelDownload: needsModelDownload
        )
    }
}
#endif
