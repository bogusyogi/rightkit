#if os(iOS)
/// What a failed dictation offers: the one thing that can fix it.
public enum ComposerDictationRecovery: Equatable, Sendable {
    case openSettings
    case downloadModel
    case retry
}

extension ComposerDictationSession {
    /// Nil while nothing failed. A refused microphone comes before a missing model.
    public var recovery: ComposerDictationRecovery? {
        guard error != nil else { return nil }
        if needsMicrophoneSettings { return .openSettings }
        return needsModelDownload ? .downloadModel : .retry
    }
}
#endif
