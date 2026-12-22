#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
/// Which model setup actions are open for a phase.
public enum ModelSetupActions {
    public static func canPrepare(_ phase: ModelPhase, requiresEntitlement: Bool, isEntitled: Bool) -> Bool {
        !(phase == .downloading || phase == .validating || phase == .ready)
            && (!requiresEntitlement || isEntitled)
    }

    public static func canRemove(_ phase: ModelPhase) -> Bool {
        phase == .downloaded || phase == .installed || phase == .ready
    }
}
#endif
