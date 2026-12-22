import CryptoKit
import Foundation
import RightKitStore

public enum TranscriptCloudSyncStatus: Equatable, Sendable {
    case disabled
    case unavailable(String)
    case ready
}

public struct TranscriptCloudSyncResult: Equatable, Sendable {
    public let uploaded: Int
    public let downloaded: Int
    public let status: TranscriptCloudSyncStatus

    public init(uploaded: Int, downloaded: Int, status: TranscriptCloudSyncStatus) {
        self.uploaded = uploaded
        self.downloaded = downloaded
        self.status = status
    }
}

public enum TranscriptCloudSyncError: LocalizedError {
    case persistence(String)
    case malformedRecord(String)

    public var errorDescription: String? {
        switch self {
        case let .persistence(message), let .malformedRecord(message): message
        }
    }
}

public struct TranscriptCloudSyncConfiguration: Sendable {
    public var appName: String
    public var containerIdentifier: String
    public var zoneName: String
    public var subscriptionID: String
    public var recordType: String
    public var enabledKey: String
    public var originMetadataKey: String
    /// Prefix hashed with a non-UUID record name to derive its stable logical id.
    public var recordIDNamespace: String
    public var stateURL: URL
    public var defaultSource: String
    /// Lowercased sources this device writes itself; used to settle equal-version conflicts.
    public var ownSources: Set<String>
    public var deviceID: @Sendable () -> String

    public init(
        appName: String,
        containerIdentifier: String,
        zoneName: String,
        subscriptionID: String,
        recordType: String,
        enabledKey: String,
        originMetadataKey: String,
        recordIDNamespace: String,
        stateURL: URL,
        defaultSource: String,
        ownSources: Set<String>,
        deviceID: @escaping @Sendable () -> String
    ) {
        self.appName = appName
        self.containerIdentifier = containerIdentifier
        self.zoneName = zoneName
        self.subscriptionID = subscriptionID
        self.recordType = recordType
        self.enabledKey = enabledKey
        self.originMetadataKey = originMetadataKey
        self.recordIDNamespace = recordIDNamespace
        self.stateURL = stateURL
        self.defaultSource = defaultSource
        self.ownSources = ownSources
        self.deviceID = deviceID
    }
}

/// Stable logical id of a cloud transcript record, whatever its record name looks like.
public enum TranscriptCloudRecordIdentity {
    public static func logicalID(_ raw: String, namespace: String) -> UUID {
        if raw.hasPrefix("cloudkit-"), let id = UUID(uuidString: String(raw.dropFirst(9))) {
            return id
        }
        if let id = UUID(uuidString: raw) { return id }
        var input = Data(namespace.utf8)
        input.append(contentsOf: raw.utf8)
        var bytes = Array(SHA256.hash(data: input).prefix(16))
        bytes[6] = (bytes[6] & 0x0f) | 0x50
        bytes[8] = (bytes[8] & 0x3f) | 0x80
        return UUID(uuid: (bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                           bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]))
    }
}

private struct TranscriptLibraryCloudAdapter: CloudSyncAdapter {
    typealias Item = LibraryTranscript

    let library: TranscriptFileLibrary
    let sharedStore: TranscriptLedger
    let configuration: TranscriptCloudSyncConfiguration
    var recordType: String { configuration.recordType }
    let conflictPolicy: SyncConflictPolicy = .lastWriterWins

    func itemID(of item: LibraryTranscript) -> String { item.id.uuidString }
    func version(of item: LibraryTranscript) -> Date { item.updatedAt }
    func createdAt(of item: LibraryTranscript) -> Date { item.createdAt }
    func recordName(forItemID id: String) -> String { id }
    func itemID(forDeletedRecordName name: String) -> String? {
        name.isEmpty ? nil : TranscriptCloudRecordIdentity.logicalID(name, namespace: configuration.recordIDNamespace).uuidString
    }

    func encode(_ item: LibraryTranscript) -> [String: SyncValue] {
        var metadata = item.metadata
        metadata[configuration.originMetadataKey] = item.originDeviceID ?? configuration.deviceID()
        let metadataData = try? JSONEncoder().encode(metadata)
        var fields: [String: SyncValue] = [
            "id": .string(item.id.uuidString),
            "text": .string(item.text),
            "rawText": .string(item.rawText),
            "createdAt": .date(item.createdAt),
            "updatedAt": .date(item.updatedAt),
            "source": .string(item.source),
            "folder": item.folder.map(SyncValue.string) ?? .null,
            "tags": item.tags.isEmpty ? .null : .strings(item.tags),
        ]
        if let metadataData { fields["metadataJSON"] = .data(metadataData) }
        return fields
    }

    func decode(_ record: SyncRecord) throws -> SyncRemoteChange<LibraryTranscript> {
        let fallbackDate = record.modifiedAt ?? record.createdAt ?? Date()
        let rawID = record.fields["id"]?.stringValue.flatMap { $0.isEmpty ? nil : $0 } ?? record.recordName
        guard !rawID.isEmpty,
              let updatedAt = record.fields["updatedAt"]?.dateValue ?? (record.modifiedAt ?? record.createdAt)
        else {
            throw TranscriptCloudSyncError.malformedRecord("CloudKit record \(record.recordName) is missing id or updatedAt")
        }
        let id = TranscriptCloudRecordIdentity.logicalID(rawID, namespace: configuration.recordIDNamespace)
        if let deletedAt = record.fields["deletedAt"]?.dateValue {
            return .tombstone(itemID: id.uuidString, version: deletedAt)
        }
        guard let text = record.fields["text"]?.stringValue,
              let rawText = record.fields["rawText"]?.stringValue
        else {
            throw TranscriptCloudSyncError.malformedRecord("CloudKit record \(record.recordName) is missing transcript fields")
        }
        let createdAt = record.fields["createdAt"]?.dateValue ?? record.createdAt ?? fallbackDate
        let metadata: [String: String]
        if let data = record.fields["metadataJSON"]?.dataValue {
            guard let decoded = try? JSONDecoder().decode([String: String].self, from: data) else {
                throw TranscriptCloudSyncError.malformedRecord("CloudKit record \(record.recordName) has invalid metadata")
            }
            metadata = decoded
        } else if record.fields["metadataJSON"] == nil {
            metadata = [:]
        } else {
            throw TranscriptCloudSyncError.malformedRecord("CloudKit record \(record.recordName) has invalid metadata")
        }
        let origin = metadata[configuration.originMetadataKey]
            ?? record.fields["originDeviceID"]?.stringValue
        var userMetadata = metadata
        userMetadata.removeValue(forKey: configuration.originMetadataKey)
        let tags: [String]
        if let value = record.fields["tags"] {
            guard let decoded = value.stringsValue else {
                throw TranscriptCloudSyncError.malformedRecord("CloudKit record \(record.recordName) has invalid tags")
            }
            tags = decoded
        } else {
            tags = []
        }
        let transcript = LibraryTranscript(
            id: id,
            text: text,
            rawText: rawText,
            createdAt: createdAt,
            updatedAt: updatedAt,
            source: record.fields["source"]?.stringValue ?? configuration.defaultSource,
            audioRelativePath: nil,
            tags: tags,
            folder: record.fields["folder"]?.stringValue,
            metadata: userMetadata,
            originDeviceID: origin
        )
        return .upsert(transcript)
    }

    func tombstoneFields(itemID: String, deletedAt: Date) -> [String: SyncValue] {
        SyncTombstone.fields(
            idKey: "id",
            itemID: itemID,
            deletedAt: deletedAt,
            deletedAtKey: "deletedAt",
            updatedAtKey: "updatedAt",
            clearing: ["text", "rawText", "createdAt", "source", "tags", "folder", "metadataJSON"]
        )
    }

    func resolve(local: LibraryTranscript, remote: LibraryTranscript) -> SyncResolution {
        if remote.updatedAt < local.updatedAt { return .uploadLocal }
        if remote.updatedAt > local.updatedAt { return .applyRemote }
        let source = local.source.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard configuration.ownSources.contains(source),
              local.originDeviceID == nil || local.originDeviceID == configuration.deviceID()
        else { return .keepBoth }
        if remote.source.caseInsensitiveCompare(local.source) != .orderedSame { return .uploadLocal }
        if let origin = local.originDeviceID, remote.originDeviceID != origin { return .uploadLocal }
        return .keepBoth
    }

    func loadLocal() async throws -> [LibraryTranscript] {
        let blocked = Set(sharedStore.transcriptTombstones.keys).union(sharedStore.legacyLocalDeletionIDs)
        let current = library.all()
        let retained = current.filter { !blocked.contains($0.id) }
        if retained.count != current.count {
            guard library.replaceAll(retained, mutationOrigin: .cloudMerge, cloudTombstones: {
                Set(sharedStore.transcriptTombstones.keys).union(sharedStore.legacyLocalDeletionIDs)
            }) else {
                throw TranscriptCloudSyncError.persistence("couldn't remove locally deleted transcripts")
            }
        }
        return retained
    }

    func apply(upserts: [LibraryTranscript], deletedIDs: Set<String>) async throws {
        let ids = Set(deletedIDs.compactMap(UUID.init(uuidString:)))
        if !ids.isEmpty {
            guard sharedStore.applyCloudTranscriptDeletions(ids) == ids.count else {
                throw TranscriptCloudSyncError.persistence("couldn't persist downloaded transcript deletions")
            }
        }
        var merged = library.all().filter { !ids.contains($0.id) }
        for remote in upserts where !ids.contains(remote.id) {
            if let local = merged.first(where: { $0.id == remote.id }), local.updatedAt > remote.updatedAt {
                continue
            }
            merged.removeAll { $0.id == remote.id }
            merged.append(remote)
        }
        guard library.replaceAll(merged, mutationOrigin: .cloudMerge, cloudTombstones: {
            Set(sharedStore.transcriptTombstones.keys).union(sharedStore.legacyLocalDeletionIDs)
        }) else {
            throw TranscriptCloudSyncError.persistence("couldn't save synced transcripts")
        }
    }

    func accountDidSwitch(from _: String, to current: String) async throws {
        guard sharedStore.activateCloudScope(current) else {
            throw TranscriptCloudSyncError.persistence("CloudKit account scope did not persist")
        }
    }
}

/// Syncs transcript history and its deletion ledger through the private CloudKit database.
public actor TranscriptLibraryCloudSync {
    public let configuration: TranscriptCloudSyncConfiguration

    private let library: TranscriptFileLibrary
    private let sharedStore: TranscriptLedger
    private let makeTransport: () -> any SyncTransport
    private let enabledStore: UserDefaultsSyncEnabledStore
    private var transport: (any SyncTransport)?
    private var engine: CloudSyncEngine<TranscriptLibraryCloudAdapter>?
    private let messages: SyncMessages
    private var generation: UInt64 = 0

    public init(
        configuration: TranscriptCloudSyncConfiguration,
        library: TranscriptFileLibrary,
        sharedStore: TranscriptLedger,
        defaults: UserDefaults = .standard,
        transport: (any SyncTransport)? = nil
    ) {
        self.configuration = configuration
        self.library = library
        self.sharedStore = sharedStore
        self.messages = SyncMessages(appName: configuration.appName)
        let container = configuration.containerIdentifier
        let zone = configuration.zoneName
        let subscription = configuration.subscriptionID
        self.makeTransport = {
            transport ?? CloudKitSyncTransport(
                containerIdentifier: container,
                zoneName: zone,
                subscriptionID: subscription
            )
        }
        self.enabledStore = UserDefaultsSyncEnabledStore(key: configuration.enabledKey, defaults: defaults)
    }

    private func ensureTransport() -> any SyncTransport {
        if let transport { return transport }
        let transport = makeTransport()
        self.transport = transport
        return transport
    }

    private func ensureEngine() -> CloudSyncEngine<TranscriptLibraryCloudAdapter> {
        if let engine { return engine }
        let transport = ensureTransport()
        var engineConfiguration = CloudSyncConfiguration()
        engineConfiguration.publication = .sequentialOldestFirst
        engineConfiguration.messages = messages
        let engine = CloudSyncEngine(
            adapter: TranscriptLibraryCloudAdapter(library: library, sharedStore: sharedStore, configuration: configuration),
            transport: transport,
            stateStore: FileSyncStateStore(fileURL: configuration.stateURL),
            enabledStore: enabledStore,
            configuration: engineConfiguration
        )
        self.engine = engine
        return engine
    }

    public var isEnabled: Bool { enabledStore.isEnabled }
    public func setEnabled(_ enabled: Bool) async {
        if enabled != enabledStore.isEnabled { generation &+= 1 }
        if let engine {
            await engine.setEnabled(enabled)
        } else {
            enabledStore.setEnabled(enabled)
        }
    }
    public func accountDidChange() async {
        generation &+= 1
        _ = sharedStore.deactivateCloudScope(ifMatches: sharedStore.cloudSyncScope)
        if let engine { await engine.accountDidChange() }
    }
    public func retryDelayRemaining() async -> TimeInterval? {
        guard let engine else { return nil }
        return await engine.retryDelayRemaining()
    }

    public func status() async -> TranscriptCloudSyncStatus {
        guard enabledStore.isEnabled else { return .disabled }
        do {
            switch try await ensureTransport().accountState() {
            case .available: return .ready
            case .noAccount: return .unavailable(messages.noAccount)
            case .restricted: return .unavailable(messages.restricted)
            case .couldNotDetermine: return .unavailable(messages.undetermined)
            case .temporarilyUnavailable: return .unavailable(messages.temporarilyUnavailable)
            }
        } catch {
            return .unavailable(messages.failure(for: error))
        }
    }

    public func sync() async -> TranscriptCloudSyncResult {
        guard enabledStore.isEnabled else {
            return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
        }
        let operationGeneration = generation
        let engine = ensureEngine()
        let transport = ensureTransport()
        let scope: String?
        do {
            scope = try await transport.accountIdentity()
            guard enabledStore.isEnabled, generation == operationGeneration else {
                return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
            }
            if let scope, !sharedStore.activateCloudScope(scope) {
                throw TranscriptCloudSyncError.persistence("CloudKit account scope did not persist")
            }
        } catch {
            return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .unavailable(messages.failure(for: error)))
        }
        let pending = sharedStore.pendingCloudDeletionIDs
        var preparation: SyncResult?
        if !pending.isEmpty, let scope, await engine.snapshot.accountID != scope {
            let result = await engine.sync()
            guard enabledStore.isEnabled, generation == operationGeneration else {
                return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
            }
            guard case .ready = result.status, await engine.snapshot.accountID == scope else {
                return productResult(result)
            }
            preparation = result
        }
        var durablyQueued = Set<UUID>()
        for id in pending {
            guard enabledStore.isEnabled, generation == operationGeneration else {
                return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
            }
            do {
                try await engine.markDeleted(id.uuidString)
                guard enabledStore.isEnabled, generation == operationGeneration else {
                    return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
                }
                durablyQueued.insert(id)
            } catch {
                return TranscriptCloudSyncResult(
                    uploaded: 0,
                    downloaded: 0,
                    status: .unavailable("iCloud sync will retry. (deletion queue: \(String(error.localizedDescription.prefix(100))))")
                )
            }
        }
        guard enabledStore.isEnabled, generation == operationGeneration else {
            return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
        }
        let result = await engine.sync()
        guard enabledStore.isEnabled, generation == operationGeneration else {
            return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
        }
        let snapshot = await engine.snapshot
        let remaining = Set(snapshot.pendingDeletions.compactMap(UUID.init(uuidString:)))
        guard enabledStore.isEnabled, generation == operationGeneration else {
            return TranscriptCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
        }
        if snapshot.accountID == scope {
            let confirmed = Set(snapshot.tombstones.keys.compactMap(UUID.init(uuidString:))).subtracting(remaining)
            let missing = confirmed.filter {
                sharedStore.transcriptTombstones[$0] == nil || sharedStore.pendingCloudDeletionIDs.contains($0)
            }
            if !missing.isEmpty {
                let aliases = Dictionary(uniqueKeysWithValues: missing.map { ($0, snapshot.aliases[$0.uuidString] ?? []) })
                guard sharedStore.applyCloudTranscriptDeletions(missing, aliases: aliases) == missing.count else {
                    return TranscriptCloudSyncResult(
                        uploaded: result.uploaded, downloaded: result.downloaded,
                        status: .unavailable("iCloud sync will retry. (shared deletion ledger couldn't persist)")
                    )
                }
            }
        }
        let acknowledged: Set<UUID> = snapshot.accountID == scope
            ? durablyQueued.subtracting(remaining).filter { snapshot.tombstones[$0.uuidString] != nil }
            : []
        if !acknowledged.isEmpty {
            _ = sharedStore.acknowledgeCloudDeletions(acknowledged)
        }
        return productResult(result, preparation: preparation)
    }

    private func productResult(_ result: SyncResult, preparation: SyncResult? = nil) -> TranscriptCloudSyncResult {
        let status: TranscriptCloudSyncStatus
        switch result.status {
        case .disabled: status = .disabled
        case let .unavailable(message): status = .unavailable(message)
        case .ready: status = .ready
        }
        return TranscriptCloudSyncResult(
            uploaded: result.uploaded + (preparation?.uploaded ?? 0),
            downloaded: result.downloaded + (preparation?.downloaded ?? 0), status: status
        )
    }

    public func markDeleted(_ id: UUID) async -> Bool {
        let operationGeneration = generation
        guard sharedStore.markTranscriptsDeleted([id]) == 1 else { return false }
        guard let engine, let scope = sharedStore.cloudSyncScope else { return true }
        let boundAccount = await engine.snapshot.accountID
        guard generation == operationGeneration else { return false }
        guard boundAccount == scope else { return true }
        do {
            try await engine.markDeleted(id.uuidString)
            return generation == operationGeneration
        } catch {
            return false
        }
    }
}
