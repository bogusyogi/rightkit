/// The order in which turning Apple-device sync on or off is applied.
public enum AppleSyncToggle {
    /// Transcript sync is set first, then credential sync. Turning it on then runs a sync pass and
    /// re-resolves the entitlement. `setCredentials` returns the number of conflicting items.
    /// Returns that number when turned on, and nil when turned off.
    @MainActor
    public static func apply(
        _ enabled: Bool,
        setTranscripts: @MainActor (Bool) async -> Void,
        setCredentials: @MainActor (Bool) -> Int,
        sync: @MainActor () async -> Void,
        resolveEntitlement: @MainActor () async -> Void
    ) async -> Int? {
        await setTranscripts(enabled)
        let conflicts = setCredentials(enabled)
        guard enabled else { return nil }
        await sync()
        await resolveEntitlement()
        return conflicts
    }

    /// When the sync screen appears with sync on: transcript sync is switched on again, then run.
    @MainActor
    public static func resume(
        _ enabled: Bool,
        setTranscripts: @MainActor (Bool) async -> Void,
        sync: @MainActor () async -> Void
    ) async {
        guard enabled else { return }
        await setTranscripts(true)
        await sync()
    }
}

public extension TranscriptCloudSyncStatus {
    /// The reason sync is unavailable, or "" when it is ready or turned off.
    var unavailableMessage: String {
        if case let .unavailable(message) = self { return message }
        return ""
    }

    /// The state's name for a log line.
    var name: String {
        switch self {
        case .ready: "ready"
        case .disabled: "disabled"
        case .unavailable: "unavailable"
        }
    }
}
