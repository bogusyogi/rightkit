// The host-side half of the sync bookkeeping: which local item each synced item id maps to, and the
// Mac queue-routing state. `CloudSyncState` owns everything generic.

import Foundation
import RightKitCloudSync

struct IngestSyncLedger: Codable, Equatable {
    struct Item: Codable, Equatable {
        var artifact: UUID
        /// Local edit time. Artifacts are immutable on the phone, so this is the
        /// artifact's creation time, or the remote `updatedAt` it was adopted at.
        var version: Date
    }

    /// item id (lowercased UUID string) -> local artifact.
    var items: [String: Item] = [:]
    /// QueueRequest id -> local job id.
    var requestJobs: [String: UUID] = [:]
    /// Last status seen per request, so UI text stays stable across relaunch.
    var requestStatus: [String: QueueRequestStatus] = [:]
    /// Request id -> transcript item id once the Mac reported done.
    var requestItem: [String: String] = [:]
    /// Mac devices seen in the zone: id -> last seen.
    var macs: [String: Date] = [:]
    /// True once at least one successful pass finished.
    var hasSynced = false
    /// Lost item ids the zone was already fetched again for. Optional: older ledgers lack it.
    var refetched: Set<String>?

    var hasRegisteredMac: Bool { !macs.isEmpty }

    func itemID(forArtifact artifact: UUID) -> String? {
        items.first { $0.value.artifact == artifact }?.key
    }
}

final class IngestSyncLedgerStore {
    private let url: URL
    private(set) var ledger = IngestSyncLedger()
    /// False while the file exists and cannot be read; nothing is written over it then.
    private(set) var isLoaded = false

    init(directory: URL, fileName: String) {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        url = directory.appendingPathComponent(fileName)
        reloadIfNeeded()
    }

    /// A damaged file is kept beside the ledger under another name and the ledger starts fresh.
    func reloadIfNeeded() {
        guard !isLoaded else { return }
        guard FileManager.default.fileExists(atPath: url.path) else {
            isLoaded = true
            return
        }
        guard let data = try? Data(contentsOf: url) else { return }
        if let decoded = try? JSONDecoder.syncStable.decode(IngestSyncLedger.self, from: data) {
            ledger = decoded
        } else {
            let aside = url.appendingPathExtension("damaged-\(UUID().uuidString)")
            guard (try? FileManager.default.moveItem(at: url, to: aside)) != nil else { return }
        }
        isLoaded = true
    }

    func mutate(_ change: (inout IngestSyncLedger) -> Void) {
        var next = ledger
        change(&next)
        guard next != ledger else { return }
        ledger = next
        save()
    }

    func replace(_ next: IngestSyncLedger) {
        ledger = next
        save()
    }

    private func save() {
        guard isLoaded else { return }
        if let data = try? JSONEncoder.syncStable.encode(ledger) {
            try? data.write(to: url, options: .atomic)
        }
    }
}

private extension JSONEncoder {
    static var syncStable: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }
}

private extension JSONDecoder {
    static var syncStable: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
