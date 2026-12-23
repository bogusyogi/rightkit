import Foundation
import RightKitStore
import Testing
@testable import RightKitCloudSync

@MainActor
private final class Host: TranscriptHistoryMutationHost {
    let transcriptHistory: TranscriptHistory
    var events: [String] = []

    init(_ history: TranscriptHistory) { transcriptHistory = history }
    func setTranscriptHydrationState(_ hydrating: Bool) {}
    func traceHistory(_ event: String, _ fields: [String: Any]) { events.append(event) }
    func showHistoryWarning(_ message: String) { events.append(message) }
    func reloadTranscripts() async {}
    func removeTranscriptRows(_ ids: Set<UUID>) { events.append("removed") }
    func syncAfterHistoryMutation() async -> TranscriptCloudSyncStatus { .ready }
    func showTranscriptsDeleted(_ count: Int, _ sync: TranscriptDeletionSync) { events.append("deleted") }
}

@MainActor
@Test func unrecordableMutationsAreReportedAndKeepTheRows() throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let library = TranscriptFileLibrary(configuration: TranscriptLibraryConfiguration(
        directory: directory, fileName: "library.json", audioDirectoryName: "Audio",
        defaultSource: "phone", didMutate: Notification.Name("test.did-mutate"), markdownTitle: "History",
        dedupeDoneKey: "test.dedupe", dedupeSource: "Watch", deviceID: { "this-device" }))
    let ledger = TranscriptLedger(defaults: nil, configuration: TranscriptLedgerConfiguration(
        appGroup: "test.\(UUID().uuidString)", lockName: "test.lock",
        keys: TranscriptLedgerKeys(
            cloudScope: "cloudScope", tombstones: "tombstones", aliases: "aliases",
            pendingCloudDeletionIDs: "pendingCloudDeletionIDs", mutationEpoch: "mutationEpoch",
            latestTranscript: "latestTranscript", latestRawTranscript: "latestRawTranscript",
            latestSessionID: "latestSessionID", latestRecordID: "latestRecordID",
            recentRawTranscripts: "recentRawTranscripts", recentRecords: "recentRecords",
            selectedPolishMode: "selectedPolishMode", advancedCleanupEnabled: "advancedCleanupEnabled",
            aiPolishEnabled: "aiPolishEnabled"),
        maxRecentTranscripts: 5, polish: { raw, _, _ in raw }))
    let host = Host(TranscriptHistory(
        ledger: ledger, library: library, sources: TranscriptHistorySources(local: "phone", sessionPrefixes: [])))
    #expect(!TranscriptHistoryMutationFlow.replace(host, id: UUID(), with: "x", failureMessage: "save"))
    TranscriptHistoryMutationFlow.remove(host, ids: [], source: "s", failureMessage: "delete")
    TranscriptHistoryMutationFlow.remove(host, ids: [UUID()], source: "s", failureMessage: "delete")
    #expect(host.events == [
        "history_transcript_replace_failed", "save", "history_transcript_delete_failed", "delete",
    ])
}
