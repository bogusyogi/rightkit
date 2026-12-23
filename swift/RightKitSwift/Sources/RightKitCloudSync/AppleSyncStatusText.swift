/// The two messages under an Apple-device sync switch.
public struct AppleSyncStatusText: Equatable, Sendable {
    public var syncMessage = ""
    public var conflictMessage = ""

    public init() {}

    /// Applies the result of ``AppleSyncToggle``: nil (sync turned off) clears both messages.
    public mutating func applyToggle(conflictCount: Int?, describe: (Int) -> String) {
        guard let conflictCount else {
            syncMessage = ""
            conflictMessage = ""
            return
        }
        conflictMessage = conflictCount > 0 ? describe(conflictCount) : ""
    }

    /// Runs one sync pass, traces it and returns its result.
    @MainActor
    public static func tracedSync(
        _ request: @MainActor () async -> TranscriptCloudSyncResult,
        trace: @MainActor (String, [String: Any]) -> Void
    ) async -> TranscriptCloudSyncResult {
        trace("cloud_sync_entered", [:])
        let result = await request()
        trace("cloud_sync_result", [
            "status": String(describing: result.status),
            "uploaded": result.uploaded,
            "downloaded": result.downloaded,
        ])
        return result
    }
}

/// How far a local deletion has travelled, for the notice the host shows.
public enum TranscriptDeletionSync: Equatable, Sendable {
    case synced
    case localOnly
    case pending

    public init(_ status: TranscriptCloudSyncStatus) {
        switch status {
        case .ready: self = .synced
        case .disabled: self = .localOnly
        case .unavailable: self = .pending
        }
    }
}
