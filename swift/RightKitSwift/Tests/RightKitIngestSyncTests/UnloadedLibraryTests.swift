import Combine
import Foundation
import RightKitCloudSync
import RightKitFS
import RightKitIngest
import Testing
@testable import RightKitIngestSync

/// The host side over the real `ArtifactStore`.
@MainActor
private final class StoreHost: IngestSyncHost {
    let store: ArtifactStore

    init(store: ArtifactStore) { self.store = store }

    var isSyncLibraryLoaded: Bool { store.loadState.isLoaded }
    var syncRecordedDeletions: Set<UUID> { store.recordedDeletions }
    func clearSyncRecordedDeletions(_ ids: Set<UUID>) throws { try store.clearRecordedDeletions(ids) }
    var syncLibraryItems: [IngestSyncLibraryItem] {
        store.artifacts.map {
            IngestSyncLibraryItem(
                id: $0.id, title: $0.title, sourceInput: $0.sourceInput, kind: $0.kind.rawValue,
                createdAt: $0.createdAt, textURL: store.textFileURL(for: $0)
            )
        }
    }
    var syncLibraryChanges: AnyPublisher<Void, Never> { store.$artifacts.map { _ in () }.eraseToAnyPublisher() }
    func hasSyncLibraryItem(_ id: UUID) -> Bool { store.artifact(id: id) != nil }
    func saveSynced(_ transcript: TranscriptPayload) throws -> UUID {
        let outcome = JobOutcome(
            title: transcript.title ?? "", text: transcript.text, kind: .text, sourceInput: transcript.source
        )
        return try store.save(outcome: outcome, job: Job(input: transcript.source, kind: .text)).id
    }
    func deleteSyncLibraryItem(_ id: UUID) throws {
        if let artifact = store.artifact(id: id) { try store.delete(artifact) }
    }
    func applyMacStatus(requestID: String, status: QueueRequestStatus, detail: String?) {}
    func completeFromMac(requestID: String, itemID: UUID) {}
    func connectMacQueue(
        dispatch: @escaping @MainActor (_ jobID: UUID, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    ) {}
}

/// One install: a data folder that outlives each "launch" of the store and runner.
@MainActor
private struct Install {
    let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-ingest-sync-\(UUID().uuidString)", isDirectory: true)
    let transport = InMemorySyncTransport()
    let enabled = InMemorySyncEnabledStore(enabled: true)
    let messages = SyncMessages(appName: "Test")

    var indexURL: URL { directory.appendingPathComponent("data/artifacts/index.json") }

    func store() throws -> ArtifactStore {
        ArtifactStore(root: try RightKitAppRoot(root: directory.appendingPathComponent("data"), name: "Test"))
    }

    func sync(_ store: ArtifactStore) async -> SyncResult {
        let bridge = IngestSyncBridge(
            host: StoreHost(store: store),
            ledgerStore: IngestSyncLedgerStore(directory: directory, fileName: "ledger.json"),
            deviceID: { "phone" }
        )
        let runner = IngestSyncRunner(
            transport: transport, bridge: bridge, directory: directory, stateFileName: "state.json",
            enabledStore: enabled, deviceName: "Phone", messages: messages,
            report: { _ in }, catchUp: {}
        )
        return await runner.sync()
    }

    @discardableResult
    func add(_ text: String, to store: ArtifactStore) throws -> Artifact {
        try store.save(
            outcome: JobOutcome(title: text, text: text, kind: .text, sourceInput: text),
            job: Job(input: text, kind: .text)
        )
    }

    func artifactJSON(_ artifact: Artifact) -> URL {
        directory.appendingPathComponent("data/artifacts/\(artifact.id.uuidString)/artifact.json")
    }

    func tombstoneCount() async -> Int {
        await transport.allRecords().values.filter {
            $0.recordType == IngestCloud.RecordType.transcript && $0.fields["deletedAt"]?.dateValue != nil
        }.count
    }

    func cleanUp() { try? FileManager.default.removeItem(at: directory) }
}

@MainActor
@Test func unreadableIndexSyncsNothingAndIsNotWrittenOver() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    try install.add("one", to: store)
    #expect(await install.sync(store).status == .ready)
    let saves = await install.transport.saveCallCount
    let fetches = await install.transport.fetchCount

    // A directory where the index belongs cannot be read.
    try FileManager.default.removeItem(at: install.indexURL)
    try FileManager.default.createDirectory(at: install.indexURL, withIntermediateDirectories: false)
    let relaunched = try install.store()
    #expect(!relaunched.loadState.isLoaded)
    #expect(throws: ArtifactStoreError.libraryNotLoaded) { try install.add("two", to: relaunched) }

    let result = await install.sync(relaunched)
    #expect(result.status == .unavailable(install.messages.libraryUnavailable))
    #expect(result.uploaded == 0)
    #expect(await install.transport.saveCallCount == saves)
    #expect(await install.transport.fetchCount == fetches)
    #expect(await install.tombstoneCount() == 0)
}

@MainActor
@Test func damagedIndexWithWholeFoldersIsRebuilt() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let first = try install.add("one", to: store)
    let second = try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    let damaged = Data("{truncated".utf8)
    try damaged.write(to: install.indexURL)

    let relaunched = try install.store()
    #expect(relaunched.loadState == .loaded)
    #expect(Set(relaunched.artifacts.map(\.id)) == [first.id, second.id])
    let folder = install.indexURL.deletingLastPathComponent()
    let kept = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        .filter { $0.hasPrefix("index.json.damaged-") }
    #expect(kept.count == 1)
    for name in kept { #expect(try Data(contentsOf: folder.appendingPathComponent(name)) == damaged) }
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 0)
}

@MainActor
@Test func damagedIndexWithOneBadFolderStopsSync() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    try install.add("one", to: store)
    let bad = try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    let saves = await install.transport.saveCallCount
    let damaged = Data("{truncated".utf8)
    try damaged.write(to: install.indexURL)
    try FileManager.default.removeItem(at: install.artifactJSON(bad))

    let relaunched = try install.store()
    #expect(!relaunched.loadState.isLoaded)
    let result = await install.sync(relaunched)
    #expect(result.status == .unavailable(install.messages.libraryUnavailable))
    #expect(await install.transport.saveCallCount == saves)
    #expect(await install.tombstoneCount() == 0)
    #expect(try Data(contentsOf: install.indexURL) == damaged)
}

@MainActor
@Test func firstRunWithoutAnIndexSyncs() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    #expect(store.loadState == .empty)
    try install.add("one", to: store)
    let result = await install.sync(store)
    #expect(result.status == .ready)
    #expect(result.uploaded == 1)
}

@MainActor
@Test func userDeletionMakesExactlyOneTombstone() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let gone = try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)

    try store.delete(gone)
    let relaunched = try install.store()
    #expect(relaunched.recordedDeletions == [gone.id])
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 1)
    #expect(relaunched.recordedDeletions.isEmpty)
}

@MainActor
@Test func itemSavedAfterALostLibraryMakesNoTombstone() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try FileManager.default.removeItem(at: install.indexURL.deletingLastPathComponent())

    let relaunched = try install.store()
    try install.add("three", to: relaunched)
    #expect(relaunched.loadState == .loaded)
    #expect(await install.sync(relaunched).status == .ready)
    #expect(Set(relaunched.artifacts.map(\.title)) == ["one", "two", "three"])
    #expect(relaunched.artifacts.count == 3)
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 0)
}

@MainActor
@Test func crashBetweenTombstoneAndClearIsHarmless() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let gone = try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try store.delete(gone)

    // The tombstone is stored; the record cannot be rewritten, as if the app died first.
    let record = install.indexURL.deletingLastPathComponent().appendingPathComponent("deletions.json").path
    try FileManager.default.setAttributes([.immutable: true], ofItemAtPath: record)
    defer { try? FileManager.default.setAttributes([.immutable: false], ofItemAtPath: record) }
    #expect(await install.sync(store).status == .ready)
    #expect(store.recordedDeletions == [gone.id])
    try FileManager.default.setAttributes([.immutable: false], ofItemAtPath: record)

    let relaunched = try install.store()
    #expect(await install.sync(relaunched).status == .ready)
    #expect(relaunched.recordedDeletions.isEmpty)
    #expect(relaunched.artifacts.count == 1)
    #expect(await install.tombstoneCount() == 1)
}

@MainActor
@Test func deletionWhileSyncIsOffIsSentWhenItIsOn() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let gone = try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)

    install.enabled.setEnabled(false)
    try store.delete(gone)
    #expect(await install.sync(store).status == .disabled)
    #expect(await install.tombstoneCount() == 0)

    install.enabled.setEnabled(true)
    let relaunched = try install.store()
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 1)
}

@MainActor
@Test func deletionOfAnotherAccountIsNotSentToThisOne() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let gone = try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try store.delete(gone)

    await install.transport.setAccountID("other-account")
    await install.transport.deleteZone()
    #expect(await install.sync(store).status == .ready)
    #expect(await install.tombstoneCount() == 0)
    #expect(store.artifacts.count == 1)
    #expect(store.recordedDeletions == [gone.id])
}

@MainActor
@Test func unreadableDeletionRecordStopsSync() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    try install.add("one", to: store)
    #expect(await install.sync(store).status == .ready)
    let saves = await install.transport.saveCallCount
    try Data("{".utf8).write(
        to: install.indexURL.deletingLastPathComponent().appendingPathComponent("deletions.json")
    )

    let relaunched = try install.store()
    #expect(!relaunched.loadState.isLoaded)
    #expect(await install.sync(relaunched).status == .unavailable(install.messages.libraryUnavailable))
    #expect(await install.transport.saveCallCount == saves)
}

@MainActor
@Test func lostLibraryMakesNoTombstoneAndIsFetchedAgain() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    try install.add("one", to: store)
    try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try FileManager.default.removeItem(at: install.indexURL.deletingLastPathComponent())

    let relaunched = try install.store()
    #expect(relaunched.loadState == .empty)
    #expect(await install.sync(relaunched).status == .ready)
    #expect(Set(relaunched.artifacts.map(\.title)) == ["one", "two"])
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 0)
}

@MainActor
@Test func indexEmptiedByTheUserMakesOneTombstonePerItem() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let first = try install.add("one", to: store)
    let second = try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try store.delete(first)
    try store.delete(second)

    let relaunched = try install.store()
    #expect(relaunched.loadState == .loaded)
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 2)
}

@MainActor
@Test func folderTheIndexOmitsIsRestoredAndNotTombstoned() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let first = try install.add("one", to: store)
    let stale = try Data(contentsOf: install.indexURL)
    let second = try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)
    try stale.write(to: install.indexURL)

    let relaunched = try install.store()
    #expect(Set(relaunched.artifacts.map(\.id)) == [first.id, second.id])
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 0)
}

@MainActor
@Test func failedIndexWriteDuringDeleteEndsAsADeletion() async throws {
    let install = Install()
    defer { install.cleanUp() }
    let store = try install.store()
    let gone = try install.add("one", to: store)
    let kept = try install.add("two", to: store)
    #expect(await install.sync(store).status == .ready)

    // An immutable index cannot be replaced.
    let index = install.indexURL.path
    try FileManager.default.setAttributes([.immutable: true], ofItemAtPath: index)
    defer { try? FileManager.default.setAttributes([.immutable: false], ofItemAtPath: index) }
    #expect(throws: (any Error).self) { try store.delete(gone) }
    try FileManager.default.setAttributes([.immutable: false], ofItemAtPath: index)

    let relaunched = try install.store()
    #expect(relaunched.artifacts.map(\.id) == [kept.id])
    #expect(await install.sync(relaunched).status == .ready)
    #expect(await install.tombstoneCount() == 1)
    let records = await install.transport.allRecords().values
    #expect(!records.contains { $0.fields["text"]?.stringValue == "" })
}
