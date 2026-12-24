import Foundation
import RightKitStore

/// What a history edit or deletion needs from the screen that asked for it.
@MainActor
public protocol TranscriptHistoryMutationHost: AnyObject {
    var transcriptHistory: TranscriptHistory { get }
    func setTranscriptHydrationState(_ hydrating: Bool)
    func traceHistory(_ event: String, _ fields: [String: Any])
    func showHistoryWarning(_ message: String)
    func reloadTranscripts() async
    func removeTranscriptRows(_ ids: Set<UUID>)
    func syncAfterHistoryMutation() async -> TranscriptCloudSyncStatus
    func showTranscriptsDeleted(_ count: Int, _ sync: TranscriptDeletionSync)
}

/// Edits and deletions of history: a change the ledger cannot record is reported and undone on
/// screen; a recorded deletion is shown, synced, then announced.
@MainActor
public enum TranscriptHistoryMutationFlow {
    /// What an edit saves: the trimmed text, or nil for a blank one, which is never saved.
    public nonisolated static func editedText(_ draft: String) -> String? {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    @discardableResult
    public static func replace<H: TranscriptHistoryMutationHost>(
        _ host: H, id: UUID, with text: String, failureMessage: String
    ) -> Bool {
        guard host.transcriptHistory.replace(id: id, with: text) else {
            host.traceHistory("history_transcript_replace_failed", ["id": id.uuidString])
            host.showHistoryWarning(failureMessage)
            return false
        }
        return true
    }

    public static func remove<H: TranscriptHistoryMutationHost>(
        _ host: H, ids: Set<UUID>, source: String, failureMessage: String
    ) {
        switch host.transcriptHistory.remove(ids, onHydrating: { host.setTranscriptHydrationState($0) }) {
        case .nothing:
            return
        case let .failed(requested, persisted):
            host.traceHistory("history_transcript_delete_failed", [
                "source": source,
                "requested_count": requested,
                "persisted_count": persisted,
            ])
            host.showHistoryWarning(failureMessage)
            Task { await host.reloadTranscripts() }
        case .removed:
            host.removeTranscriptRows(ids)
            host.traceHistory("history_transcript_deleted", [
                "source": source,
                "count": ids.count,
            ])
            Task {
                let status = await host.syncAfterHistoryMutation()
                host.showTranscriptsDeleted(ids.count, TranscriptDeletionSync(status))
            }
        }
    }
}
