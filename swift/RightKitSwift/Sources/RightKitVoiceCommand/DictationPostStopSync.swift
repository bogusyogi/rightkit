import Foundation

public struct DictationSyncReport: Equatable, Sendable {
    public let status: String
    public let uploaded: Int
    public let downloaded: Int

    public init(status: String, uploaded: Int, downloaded: Int) {
        self.status = status
        self.uploaded = uploaded
        self.downloaded = downloaded
    }
}

/// After a stop: reload history, then sync it, holding one background task for both.
@MainActor
public enum DictationPostStopSync {
    public typealias Work = @MainActor @Sendable () async -> Void

    @discardableResult
    public static func request(
        sessionID: String,
        owner: String,
        inBackground: @escaping @MainActor @Sendable (_ name: String, _ work: @escaping Work) async -> Void,
        rehydrate: @escaping Work,
        sync: @escaping @MainActor @Sendable () async -> DictationSyncReport,
        trace: @escaping @MainActor @Sendable (_ event: String, _ fields: [String: Any]) -> Void
    ) -> Task<Void, Never> {
        Task { @MainActor in
            guard !Task.isCancelled else { return }
            trace("post_stop_sync_requested", ["session_id": sessionID, "owner": owner])
            await inBackground("post-stop-sync") {
                await rehydrate()
                let report = await sync()
                trace("post_stop_sync_completed", [
                    "session_id": sessionID,
                    "status": report.status,
                    "uploaded": report.uploaded,
                    "downloaded": report.downloaded,
                ])
            }
        }
    }
}
