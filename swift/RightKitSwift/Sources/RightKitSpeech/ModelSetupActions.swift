#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
/// Which model setup actions are open for a phase.
public enum ModelSetupActions {
    public static func canPrepare(_ phase: ModelPhase, requiresEntitlement: Bool, isEntitled: Bool) -> Bool {
        !(phase == .downloading || phase == .validating || phase == .ready)
            && !isLocked(requiresEntitlement: requiresEntitlement, isEntitled: isEntitled)
    }

    /// The model needs an entitlement the user does not have.
    public static func isLocked(requiresEntitlement: Bool, isEntitled: Bool) -> Bool {
        requiresEntitlement && !isEntitled
    }

    public static func canRemove(_ phase: ModelPhase) -> Bool {
        phase == .downloaded || phase == .installed || phase == .ready
    }
}
#endif
