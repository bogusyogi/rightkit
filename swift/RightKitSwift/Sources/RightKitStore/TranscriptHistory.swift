import Foundation

/// How the host names the device a transcript came from.
public struct TranscriptHistorySources: Sendable {
    public var local: String
    /// Session-ID prefix to source name, checked in order.
    public var sessionPrefixes: [(prefix: String, source: String)]

    public init(local: String, sessionPrefixes: [(prefix: String, source: String)]) {
        self.local = local
        self.sessionPrefixes = sessionPrefixes
    }
}

/// Keeps the visible history in step with the shared ledger and the library file.
/// A newer request or a ledger mutation during a reload discards the stale result.
@MainActor
public final class TranscriptHistory {
    private let ledger: TranscriptLedger
    private let library: TranscriptFileLibrary
    private let sources: TranscriptHistorySources
    private var generation: UInt64 = 0

    public init(ledger: TranscriptLedger, library: TranscriptFileLibrary, sources: TranscriptHistorySources) {
        self.ledger = ledger
        self.library = library
        self.sources = sources
    }

    public func invalidate(onHydrating: (Bool) -> Void) {
        generation &+= 1
        onHydrating(false)
    }

    /// Returns the history to show, or nil when this reload was superseded.
    public func reload(
        mutationOrigin: TranscriptLibraryMutationOrigin = .hydration,
        onHydrating: (Bool) -> Void
    ) async -> [LibraryTranscript]? {
        self.generation &+= 1
        let generation = self.generation
        onHydrating(true)
        defer {
            if generation == self.generation {
                onHydrating(false)
            }
        }
        let mutationEpoch = ledger.transcriptMutationEpoch
        let store = ledger
        let library = self.library
        let sources = self.sources
        let (deletedIDs, sharedDisplay, sharedRaw, existing) = await Task.detached(priority: .userInitiated) {
            let deletedIDs = Set(store.transcriptTombstones.keys)
            let sharedDisplay = store.displayTranscriptRecords.filter { !deletedIDs.contains($0.id) }
            let sharedRaw = store.recentTranscriptItems.filter { !deletedIDs.contains($0.id) }.reduce(into: [UUID: String]()) {
                $0[$1.id] = $1.text
            }
            return (deletedIDs, sharedDisplay, sharedRaw, library.all())
        }.value
        let existingByID = existing.filter { !deletedIDs.contains($0.id) }.reduce(into: [UUID: LibraryTranscript]()) { result, item in
            guard let current = result[item.id] else {
                result[item.id] = item
                return
            }
            if item.updatedAt > current.updatedAt ||
               (item.updatedAt == current.updatedAt && item.createdAt > current.createdAt) ||
               (item.updatedAt == current.updatedAt && item.createdAt == current.createdAt &&
                item.rawText > current.rawText) {
                result[item.id] = item
            }
        }
        let updates = sharedDisplay.compactMap { record -> (DisplayTranscript, String, String)? in
            let sessionID = record.dogfoodSessionID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let current = existingByID[record.id]
            let prefixed = sources.sessionPrefixes.first { sessionID?.hasPrefix($0.prefix) == true }?.source
            let source = prefixed ?? current?.source ?? sources.local
            let rawText = sharedRaw[record.id] ?? record.text
            guard current?.text != record.text || current?.rawText != rawText || current?.source != source else { return nil }
            return (record, source, rawText)
        }
        let currentDeleted = await Task.detached(priority: .userInitiated) {
            (tombstones: Set(store.transcriptTombstones.keys), legacy: store.legacyLocalDeletionIDs)
        }.value
        guard generation == self.generation,
              ledger.isTranscriptMutationEpochCurrent(mutationEpoch),
              currentDeleted.tombstones == deletedIDs else { return nil }
        let deletedNow = currentDeleted.tombstones.union(currentDeleted.legacy)
        let liveUpdates = updates.filter { !deletedNow.contains($0.0.id) }
        guard generation == self.generation,
              ledger.isTranscriptMutationEpochCurrent(mutationEpoch) else { return nil }
        if !liveUpdates.isEmpty {
            let requests = liveUpdates.map { record, source, rawText in
                TranscriptFileLibrary.BatchUpsertRequest(
                    id: record.id,
                    text: record.text,
                    rawText: rawText,
                    createdAt: record.createdAt,
                    source: source,
                    metadata: [
                        "engine": record.engine?.rawValue ?? "",
                        "recordingSessionID": record.dogfoodSessionID ?? "",
                    ]
                )
            }
            _ = await Task.detached(priority: .userInitiated) {
                library.upsertBatch(requests, mutationOrigin: mutationOrigin)
            }.value
        }
        guard generation == self.generation,
              ledger.isTranscriptMutationEpochCurrent(mutationEpoch) else { return nil }
        let (hydrated, deletedAfter) = await Task.detached(priority: .userInitiated) {
            library.deduplicateLegacyTransfers()
            let deleted = Set(store.transcriptTombstones.keys).union(store.legacyLocalDeletionIDs)
            return (library.all(), deleted)
        }.value
        let items = hydrated.filter { !deletedAfter.contains($0.id) }

        guard generation == self.generation,
              ledger.isTranscriptMutationEpochCurrent(mutationEpoch) else { return nil }
        return items
    }

    /// Stores the edit in the ledger first; the library is updated only if that succeeds.
    public func replace(id: UUID, with newText: String) -> Bool {
        guard ledger.replaceTranscript(id: id, newRawText: newText) else { return false }
        let library = self.library
        Task.detached(priority: .userInitiated) {
            library.update(id) {
                $0.text = newText
                $0.rawText = newText
            }
        }
        return true
    }

    /// Deletes every transcript this device knows about and returns how many there were.
    /// `visible` adds the rows on screen that are not in the ledger or the library yet.
    /// Returns nil, with nothing removed, when the ledger could not record every deletion: a row
    /// removed without its record would come back on the next reload.
    public func clearAll(visible: Set<UUID>, onHydrating: (Bool) -> Void) -> Int? {
        let ids = Set(library.all().map(\.id))
            .union(ledger.recentTranscriptItems.map(\.id))
            .union(visible)
        guard !ids.isEmpty else {
            ledger.clearTranscripts()
            return 0
        }
        guard ledger.markTranscriptsDeleted(ids) == ids.count else { return nil }
        invalidate(onHydrating: onHydrating)
        ledger.clearTranscripts()
        library.replaceAll([])
        return ids.count
    }

    /// Tombstones the records and returns how many were persisted. The library entries
    /// are removed only when every tombstone was stored.
    public func delete(_ ids: Set<UUID>) -> Int {
        let persisted = ledger.markTranscriptsDeleted(ids)
        guard persisted == ids.count else { return persisted }
        let library = self.library
        Task.detached(priority: .userInitiated) { library.removeBatch(ids) }
        return persisted
    }
}
