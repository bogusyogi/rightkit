// The record mapping plus local persistence half of a RightKitCloudSync adapter. Item identity: a
// library transcript syncs under its lowercased local UUID (or the remote item id it was adopted
// under). QueueRequest and Device records ride the same zone feed; they travel through the engine as
// items that never have a local counterpart and are routed into the Mac-routing ledger on apply.

import Foundation
import RightKitCloudSync

/// A decoded record, or a local transcript. Local transcripts carry the file
/// holding their text instead of the text itself, so a pass that uploads
/// nothing never reads the library into memory.
enum SyncEntry: Sendable, Equatable {
    case item(SyncItem)
    /// Metadata only; the body is read from `textURL` when (and only when) the item uploads.
    case localTranscript(TranscriptPayload, textURL: URL)

    var syncItem: SyncItem {
        switch self {
        case .item(let item): return item
        case .localTranscript(let payload, _): return .transcript(payload)
        }
    }
}

struct IngestSyncAdapter: CloudSyncAdapter {
    typealias Item = SyncEntry

    let bridge: IngestSyncBridge

    var recordType: String { IngestCloud.RecordType.transcript }

    /// QueueRequest and Device records are written directly (`engine.writeDirect`) and only
    /// read from the feed: no versions, aliases, conflict resolution or tombstones.
    var directRecordTypes: Set<String> {
        [IngestCloud.RecordType.queueRequest, IngestCloud.RecordType.device]
    }

    func itemID(of item: SyncEntry) -> String { item.syncItem.itemID }
    func version(of item: SyncEntry) -> Date { item.syncItem.version }
    func createdAt(of item: SyncEntry) -> Date { item.syncItem.createdAt }

    /// Names that are not transcript ids are never resolved as hard-deleted
    /// transcripts: a deleted `qr-…`/`device-…` record must not tombstone its
    /// id forever (a Mac re-announcing itself would be blocked).
    func itemID(forDeletedRecordName name: String) -> String? {
        name.hasPrefix("qr-") || name.hasPrefix("device-") ? nil : name
    }

    func encode(_ item: SyncEntry) -> [String: SyncValue] {
        switch item {
        case .localTranscript(let payload, _), .item(.transcript(let payload)):
            return IngestSyncCodec.fields(for: payload)
        case .item(.queueRequest(let request)): return IngestSyncCodec.fields(for: request)
        case .item(.device(let device)): return IngestSyncCodec.fields(for: device)
        }
    }

    /// A local transcript's body (inline text or `textAsset`, by the 200 000-byte rule) is read
    /// from its file at upload time; an unreadable file fails only that item.
    func encodeForUpload(_ item: SyncEntry) async throws -> [String: SyncValue] {
        guard case .localTranscript(let payload, let url) = item else { return encode(item) }
        let body = SyncLazyPayload {
            let bytes = try Data(contentsOf: url)
            guard let text = String(data: bytes, encoding: .utf8) else {
                throw CloudSyncError.malformedRecord("transcript text is not UTF-8")
            }
            var full = payload
            full.text = text
            return IngestSyncCodec.bodyFields(for: full)
        }
        return try await body.merged(over: IngestSyncCodec.fields(for: payload))
    }

    func decode(_ record: SyncRecord) throws -> SyncRemoteChange<SyncEntry> {
        switch try IngestSyncCodec.decode(record) {
        case .upsert(let item): return .upsert(.item(item))
        case .tombstone(let id, let version): return .tombstone(itemID: id, version: version)
        }
    }

    func tombstoneFields(itemID: String, deletedAt: Date) -> [String: SyncValue] {
        IngestSyncCodec.tombstoneFields(itemID: itemID, deletedAt: deletedAt)
    }

    /// Library artifacts are immutable on the phone and a mapped item is the
    /// same item (pre-RightKit behaviour): an existing local copy is never
    /// overwritten or re-uploaded. Tombstones still win in the engine.
    func resolve(local: SyncEntry, remote: SyncEntry) -> SyncResolution { .keepBoth }

    func loadLocal() async throws -> [SyncEntry] { try await bridge.localTranscripts() }

    func apply(upserts: [SyncEntry], deletedIDs: Set<String>) async throws {
        try await bridge.apply(upserts: upserts.map(\.syncItem), deletedIDs: deletedIDs)
    }

    /// The previous account's library stays on this device and is offered to the
    /// new account (nothing is purged); the previous account's Mac routing state
    /// is dropped because those requests and Macs belong to another zone.
    func accountDidSwitch(from previous: String, to current: String) async throws {
        try await bridge.accountSwitched()
    }
}

struct IngestSyncLibraryNotLoaded: Error {}

/// What one main-actor read of the library, ledger and recorded deletions says about missing items.
struct IngestSyncLocalDeletions: Sendable {
    struct Item: Sendable {
        var id: String
        var artifact: UUID
    }

    /// Published, missing and deleted by the user.
    var toTombstone: [Item] = []
    /// Deleted by the user and already tombstoned; only the record is left to clear.
    var stored: [Item] = []
    /// Published and missing with no recorded deletion.
    var lost: Set<String> = []
    /// True when `lost` holds an id the zone has not been fetched again for.
    var hasNewLoss = false
}

/// Main-actor access to the host library and job queue, and the Mac-routing ledger.
@MainActor
final class IngestSyncBridge {
    let host: any IngestSyncHost
    let ledgerStore: IngestSyncLedgerStore
    let deviceID: () -> String

    init(host: any IngestSyncHost, ledgerStore: IngestSyncLedgerStore, deviceID: @escaping () -> String) {
        self.host = host
        self.ledgerStore = ledgerStore
        self.deviceID = deviceID
    }

    var ledger: IngestSyncLedger { ledgerStore.ledger }
    var isLibraryLoaded: Bool {
        ledgerStore.reloadIfNeeded()
        return host.isSyncLibraryLoaded && ledgerStore.isLoaded
    }

    // MARK: Local -> engine

    func localTranscripts() throws -> [SyncEntry] {
        guard isLibraryLoaded else { throw IngestSyncLibraryNotLoaded() }
        let libraryItems = host.syncLibraryItems
        var entries: [SyncEntry] = []
        entries.reserveCapacity(libraryItems.count)
        var next = ledgerStore.ledger
        var reverseIndex = next.artifactToItemID()
        for artifact in libraryItems {
            let known = reverseIndex[artifact.id]
            let id = known ?? artifact.id.uuidString.lowercased()
            let version = next.items[id]?.version ?? artifact.createdAt
            if known == nil {
                next.items[id] = .init(artifact: artifact.id, version: version)
                reverseIndex[artifact.id] = id
            }
            entries.append(.localTranscript(
                TranscriptPayload(
                    id: id,
                    title: artifact.title,
                    text: "",
                    source: artifact.sourceInput,
                    kind: artifact.kind,
                    createdAt: artifact.createdAt,
                    updatedAt: version,
                    originDeviceID: deviceID()
                ),
                textURL: artifact.textURL
            ))
        }
        if next != ledgerStore.ledger { try ledgerStore.replace(next) }
        return entries
    }

    /// The library item an id stands for. An unmapped id is a library item's own.
    private func artifactID(for id: String, in ledger: IngestSyncLedger) -> UUID? {
        ledger.items[id]?.artifact ?? UUID(uuidString: id)
    }

    /// Only a recorded deletion is a deletion. Nil when the library is not loaded.
    func localDeletions(state: CloudSyncState) -> IngestSyncLocalDeletions? {
        guard isLibraryLoaded else { return nil }
        let ledger = ledgerStore.ledger
        let recorded = host.syncRecordedDeletions
        var found = IngestSyncLocalDeletions()
        for id in state.tombstones.keys {
            guard let artifact = artifactID(for: id, in: ledger), recorded.contains(artifact),
                  !host.hasSyncLibraryItem(artifact) else { continue }
            found.stored.append(.init(id: id, artifact: artifact))
        }
        let published = Set(state.remoteVersions.keys)
            .union(ledger.items.keys.filter { !(state.aliases[$0] ?? []).isEmpty })
            .subtracting(state.tombstones.keys)
        for id in published.sorted() {
            let artifact = artifactID(for: id, in: ledger)
            if let artifact, host.hasSyncLibraryItem(artifact) { continue }
            if let artifact, recorded.contains(artifact) {
                found.toTombstone.append(.init(id: id, artifact: artifact))
            } else {
                found.lost.insert(id)
            }
        }
        found.hasNewLoss = !found.lost.isSubset(of: ledger.refetched ?? [])
        return found
    }

    /// The tombstones are stored: drop the mappings, then the records. A record that stays
    /// is found again in `stored`.
    func finishDeletions(_ items: [IngestSyncLocalDeletions.Item]) {
        guard !items.isEmpty else { return }
        do { try host.clearSyncRecordedDeletions(Set(items.map(\.artifact))) } catch { return }
        try? ledgerStore.mutate { for item in items { $0.items[item.id] = nil } }
    }

    /// Drops the dead mappings and remembers which ids the zone was fetched again for.
    func noteLost(_ ids: Set<String>) {
        try? ledgerStore.mutate {
            for id in ids { $0.items[id] = nil }
            $0.refetched = ids.isEmpty ? nil : ids
        }
    }

    // MARK: Engine -> local

    func apply(upserts: [SyncItem], deletedIDs: Set<String>) throws {
        guard isLibraryLoaded else { throw IngestSyncLibraryNotLoaded() }
        var ledger = ledgerStore.ledger
        do {
            try apply(upserts: upserts, deletedIDs: deletedIDs, to: &ledger)
        } catch {
            // What was applied before the failure is in the library: record it, or the next pass saves it twice.
            if ledger != ledgerStore.ledger { try? ledgerStore.replace(ledger) }
            throw error
        }
        if ledger != ledgerStore.ledger {
            try ledgerStore.replace(ledger)
        }
    }

    private func apply(upserts: [SyncItem], deletedIDs: Set<String>, to ledger: inout IngestSyncLedger) throws {
        for item in upserts {
            switch item {
            case .device(let device):
                if device.platform == .mac { ledger.macs[device.id] = device.lastSeenAt }

            case .queueRequest(let request):
                // Only this phone's own requests drive its queue rows.
                guard request.requestingDevice == deviceID() else { continue }
                ledger.requestStatus[request.id] = request.status
                if request.status == .done, let itemID = request.itemID { ledger.requestItem[request.id] = itemID }
                host.applyMacStatus(requestID: request.id, status: request.status, detail: request.statusDetail)

            case .transcript(let transcript):
                // Replay-safe: an already-mapped, still-present item is the same item.
                if let existing = ledger.items[transcript.id], host.hasSyncLibraryItem(existing.artifact) { continue }
                // Deleted here but not tombstoned yet: the next pass does that.
                if let deleted = artifactID(for: transcript.id, in: ledger),
                   host.syncRecordedDeletions.contains(deleted) { continue }
                // Replay after a failed ledger write: reuse an already-saved artifact with the same id.
                if let directID = UUID(uuidString: transcript.id), host.hasSyncLibraryItem(directID) {
                    ledger.items[transcript.id] = .init(artifact: directID, version: transcript.updatedAt)
                    continue
                }
                let saved = try host.saveSynced(transcript)
                ledger.items[transcript.id] = .init(artifact: saved, version: transcript.updatedAt)
            }
        }
        for id in deletedIDs {
            if let item = ledger.items[id], host.hasSyncLibraryItem(item.artifact) {
                try host.deleteSyncLibraryItem(item.artifact)
                // Another device's deletion, already tombstoned: not one to send.
                try host.clearSyncRecordedDeletions([item.artifact])
            }
            ledger.items[id] = nil
        }
    }

    /// A request finished on the Mac and its transcript is saved here.
    func reconcileMacCompletions(tombstones: Set<String>) {
        guard isLibraryLoaded else { return }
        var ledger = ledgerStore.ledger
        for (requestID, item) in ledger.requestItem {
            if tombstones.contains(item) {
                ledger.requestItem[requestID] = nil
                continue
            }
            guard let mapped = ledger.items[item], host.hasSyncLibraryItem(mapped.artifact) else { continue }
            host.completeFromMac(requestID: requestID, itemID: mapped.artifact)
            ledger.requestItem[requestID] = nil
        }
        if ledger != ledgerStore.ledger {
            try? ledgerStore.replace(ledger)
        }
    }

    func markSynced() { try? ledgerStore.mutate { $0.hasSynced = true } }

    func accountSwitched() throws {
        try ledgerStore.mutate {
            $0.macs = [:]
            $0.requestItem = [:]
            $0.requestStatus = [:]
            $0.hasSynced = false
            $0.refetched = nil
        }
    }
}
