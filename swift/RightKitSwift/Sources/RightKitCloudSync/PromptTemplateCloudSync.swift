import Foundation

public enum PromptTemplateCloudSyncStatus: Equatable, Sendable {
    case disabled
    case unavailable(String)
    case ready
}

public struct PromptTemplateCloudSyncResult: Equatable, Sendable {
    public let uploaded: Int
    public let downloaded: Int
    public let status: PromptTemplateCloudSyncStatus
}

/// The host's CloudKit names, defaults key, state file and user-facing messages.
public struct PromptTemplateSyncConfiguration: Sendable {
    public var containerIdentifier: String
    public var zoneName: String
    public var subscriptionID: String
    public var recordType: String
    public var enabledKey: String
    public var stateFileURL: URL
    public var messages: SyncMessages

    public init(
        containerIdentifier: String,
        zoneName: String,
        subscriptionID: String,
        recordType: String = "PromptTemplate",
        enabledKey: String,
        stateFileURL: URL,
        messages: SyncMessages
    ) {
        self.containerIdentifier = containerIdentifier
        self.zoneName = zoneName
        self.subscriptionID = subscriptionID
        self.recordType = recordType
        self.enabledKey = enabledKey
        self.stateFileURL = stateFileURL
        self.messages = messages
    }

    public var push: CloudSyncPush {
        CloudSyncPush(containerIdentifier: containerIdentifier, subscriptionID: subscriptionID, zoneName: zoneName)
    }
}

private struct PromptTemplateCloudAdapter: CloudSyncAdapter {
    typealias Item = PromptTemplate

    let store: PromptTemplateStore
    let recordType: String
    let conflictPolicy: SyncConflictPolicy = .lastWriterWins

    func itemID(of item: PromptTemplate) -> String { item.id.uuidString }
    func version(of item: PromptTemplate) -> Date { item.updatedAt }
    func createdAt(of item: PromptTemplate) -> Date { item.updatedAt }
    func itemID(forDeletedRecordName name: String) -> String? {
        UUID(uuidString: name)?.uuidString
    }

    func encode(_ item: PromptTemplate) -> [String: SyncValue] {
        [
            "id": .string(item.id.uuidString),
            "command": .string(item.command),
            "title": .string(item.title),
            "body": .string(item.body),
            "updatedAt": .date(item.updatedAt)
        ]
    }

    func decode(_ record: SyncRecord) throws -> SyncRemoteChange<PromptTemplate> {
        let rawID = record.fields["id"]?.stringValue ?? record.recordName
        guard let id = UUID(uuidString: rawID),
              let updatedAt = record.fields["updatedAt"]?.dateValue ?? record.modifiedAt
        else {
            throw CloudSyncError.malformedRecord("CloudKit record \(record.recordName) is missing id or updatedAt")
        }
        if let deletedAt = record.fields["deletedAt"]?.dateValue {
            return .tombstone(itemID: id.uuidString, version: deletedAt)
        }
        guard let command = record.fields["command"]?.stringValue,
              let title = record.fields["title"]?.stringValue,
              let body = record.fields["body"]?.stringValue
        else {
            throw CloudSyncError.malformedRecord("CloudKit record \(record.recordName) is missing template fields")
        }
        return .upsert(PromptTemplate(id: id, command: command, title: title, body: body, updatedAt: updatedAt))
    }

    func tombstoneFields(itemID: String, deletedAt: Date) -> [String: SyncValue] {
        SyncTombstone.fields(
            itemID: itemID,
            deletedAt: deletedAt,
            clearing: ["command", "title", "body"]
        )
    }

    func loadLocal() async throws -> [PromptTemplate] {
        try await MainActor.run {
            guard store.isLoaded else { throw CloudSyncError.persistence("prompt templates did not load") }
            return store.templates.filter { store.tombstones[$0.id] == nil }
        }
    }

    func apply(upserts: [PromptTemplate], deletedIDs: Set<String>) async throws {
        let ids = Set(deletedIDs.compactMap(UUID.init(uuidString:)))
        try await MainActor.run {
            guard store.isLoaded else { throw CloudSyncError.persistence("prompt templates did not load") }
            store.applyRemote(upserts: upserts, deletedIDs: ids)
        }
    }
}

public actor PromptTemplateCloudSync {
    private let configuration: PromptTemplateSyncConfiguration
    private let store: PromptTemplateStore
    private let transport: any SyncTransport
    private let stateStore: any CloudSyncStateStoring
    private let enabledStore: UserDefaultsSyncEnabledStore
    private var engine: CloudSyncEngine<PromptTemplateCloudAdapter>?
    private let messages: SyncMessages
    private var generation: UInt64 = 0

    public init(
        store: PromptTemplateStore,
        transport: any SyncTransport,
        configuration: PromptTemplateSyncConfiguration,
        defaults: UserDefaults = .standard,
        stateStore: (any CloudSyncStateStoring)? = nil
    ) {
        self.configuration = configuration
        self.messages = configuration.messages
        self.store = store
        self.transport = transport
        self.enabledStore = UserDefaultsSyncEnabledStore(key: configuration.enabledKey, defaults: defaults)
        self.stateStore = stateStore ?? FileSyncStateStore(fileURL: configuration.stateFileURL)
    }

    private func ensureEngine() -> CloudSyncEngine<PromptTemplateCloudAdapter> {
        if let engine { return engine }
        var engineConfiguration = CloudSyncConfiguration()
        engineConfiguration.messages = messages
        let engine = CloudSyncEngine(
            adapter: PromptTemplateCloudAdapter(store: store, recordType: configuration.recordType),
            transport: transport,
            stateStore: stateStore,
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

    public func retryDelayRemaining() async -> TimeInterval? {
        guard let engine else { return nil }
        return await engine.retryDelayRemaining()
    }

    public func accountDidChange() async {
        generation &+= 1
        if let engine { await engine.accountDidChange() }
    }

    public func sync() async -> PromptTemplateCloudSyncResult {
        let disabled = PromptTemplateCloudSyncResult(uploaded: 0, downloaded: 0, status: .disabled)
        guard enabledStore.isEnabled else { return disabled }
        guard await MainActor.run(body: { store.isLoaded }) else {
            return PromptTemplateCloudSyncResult(uploaded: 0, downloaded: 0, status: .unavailable(messages.libraryUnavailable))
        }
        let operationGeneration = generation
        let engine = ensureEngine()
        func stale() -> Bool { !enabledStore.isEnabled || generation != operationGeneration }

        let scope: String?
        do {
            scope = try await transport.accountIdentity()
        } catch {
            return PromptTemplateCloudSyncResult(uploaded: 0, downloaded: 0, status: .unavailable(messages.failure(for: error)))
        }
        guard !stale() else { return disabled }

        var uploaded = 0
        var downloaded = 0
        let tombstoned = await MainActor.run { Set(store.tombstones.keys.map(\.uuidString)) }
        if !tombstoned.isEmpty, let scope, await engine.snapshot.accountID != scope {
            let result = await engine.sync()
            guard !stale() else { return disabled }
            uploaded += result.uploaded
            downloaded += result.downloaded
            guard case .ready = result.status, await engine.snapshot.accountID == scope else {
                return Self.productResult(result, uploaded: uploaded, downloaded: downloaded)
            }
        }
        let known = await engine.snapshot.tombstones
        for id in tombstoned where known[id] == nil {
            do { try await engine.markDeleted(id) } catch {
                return PromptTemplateCloudSyncResult(
                    uploaded: uploaded, downloaded: downloaded,
                    status: .unavailable(
                        "iCloud sync will retry. (deletion queue: \(String(error.localizedDescription.prefix(100))))")
                )
            }
            guard !stale() else { return disabled }
        }
        let result = await engine.sync()
        guard !stale() else { return disabled }
        return Self.productResult(result, uploaded: uploaded + result.uploaded, downloaded: downloaded + result.downloaded)
    }

    private static func productResult(_ result: SyncResult, uploaded: Int, downloaded: Int) -> PromptTemplateCloudSyncResult {
        let status: PromptTemplateCloudSyncStatus
        switch result.status {
        case .disabled: status = .disabled
        case let .unavailable(message): status = .unavailable(message)
        case .ready: status = .ready
        }
        return PromptTemplateCloudSyncResult(uploaded: uploaded, downloaded: downloaded, status: status)
    }
}

struct PromptTemplateCloudRunner: CloudSyncRunning, Sendable {
    let owner: PromptTemplateCloudSync

    func sync() async -> SyncResult {
        let result = await owner.sync()
        let status: SyncStatus
        switch result.status {
        case .disabled: status = .disabled
        case let .unavailable(message): status = .unavailable(message)
        case .ready: status = .ready
        }
        return SyncResult(uploaded: result.uploaded, downloaded: result.downloaded, deleted: 0, status: status)
    }

    func retryDelayRemaining() async -> TimeInterval? {
        await owner.retryDelayRemaining()
    }

    func accountDidChange() async {
        await owner.accountDidChange()
    }

    func setEnabled(_ enabled: Bool) async {
        await owner.setEnabled(enabled)
    }
}
