import Combine
import Foundation
import RightKitCloudSync
import RightKitFS
import RightKitIngest
import Testing
@testable import RightKitIngestSync

@MainActor
private final class TrackingStoreHost: IngestSyncHost {
    let store: ArtifactStore
    private(set) var macStatuses: [(requestID: String, status: QueueRequestStatus, detail: String?)] = []
    private(set) var completedFromMac: [(requestID: String, itemID: UUID)] = []

    /// A transcript id whose save throws.
    var refusedID: String?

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
        if transcript.id == refusedID { throw CocoaError(.fileWriteOutOfSpace) }
        let outcome = JobOutcome(
            title: transcript.title ?? "", text: transcript.text, kind: .text, sourceInput: transcript.source
        )
        let artifactID = UUID(uuidString: transcript.id) ?? UUID()
        return try store.save(outcome: outcome, job: Job(input: transcript.source, kind: .text), id: artifactID).id
    }
    func deleteSyncLibraryItem(_ id: UUID) throws {
        if let artifact = store.artifact(id: id) { try store.delete(artifact) }
    }
    func applyMacStatus(requestID: String, status: QueueRequestStatus, detail: String?) {
        macStatuses.append((requestID, status, detail))
    }
    func completeFromMac(requestID: String, itemID: UUID) {
        completedFromMac.append((requestID, itemID))
    }
    func connectMacQueue(
        dispatch: @escaping @MainActor (_ jobID: UUID, _ input: String, _ createdAt: Date) async -> MacQueueOutcome,
        cancel: @escaping @MainActor (_ requestID: String) -> Void
    ) {}
}

private final class OneShotFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var fired = false

    func take() -> Bool {
        lock.withLock {
            guard !fired else { return false }
            fired = true
            return true
        }
    }
}

@MainActor
@Test func cancelPreservesMacDoneCompletionWhenServerChangesBetweenFetchAndSave() async throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-cancel-race-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

    let transport = InMemorySyncTransport()
    let enabled = InMemorySyncEnabledStore(enabled: true)
    let store = ArtifactStore(root: try RightKitAppRoot(root: dir.appendingPathComponent("data"), name: "Test"))
    let bridge = IngestSyncBridge(
        host: TrackingStoreHost(store: store),
        ledgerStore: IngestSyncLedgerStore(directory: dir, fileName: "ledger.json"),
        deviceID: { "phone-1" }
    )
    let runner = IngestSyncRunner(
        transport: transport, bridge: bridge, directory: dir, stateFileName: "state.json",
        enabledStore: enabled, deviceName: "Phone", messages: SyncMessages(appName: "Test"),
        report: { _ in }, catchUp: {}
    )

    let request = QueueRequestPayload(
        id: "req-race",
        url: "https://example.com/video",
        requestingDevice: "phone-1",
        status: .queued
    )
    try await runner.submit(request)

    // Inject the Mac finishing the request right after the phone fetches `.queued` and before its cancel save runs.
    let fired = OneShotFlag()
    await transport.setOnSave {
        guard fired.take() else { return }
        var finished = request
        finished.status = .done
        finished.itemID = "transcript-99"
        finished.executingDevice = "mac-1"
        finished.updatedAt = Date().addingTimeInterval(5)
        await transport.seed(SyncRecord(
            recordName: request.recordName,
            recordType: IngestCloud.RecordType.queueRequest,
            fields: IngestSyncCodec.fields(for: finished)
        ))
    }

    try await runner.cancel(requestID: request.id)
    await transport.setOnSave(nil)

    let server = try #require(await transport.record(request.recordName))
    #expect(server.fields["status"] == .string(QueueRequestStatus.done.rawValue))
    #expect(server.fields["itemID"] == .string("transcript-99"))
    #expect(server.fields["executingDevice"] == .string("mac-1"))
}

@MainActor
@Test func submitOrAdoptReusesExistingRemoteRecordWithoutCreatingDuplicate() async throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-submit-adopt-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

    let transport = InMemorySyncTransport()
    let enabled = InMemorySyncEnabledStore(enabled: true)
    let store = ArtifactStore(root: try RightKitAppRoot(root: dir.appendingPathComponent("data"), name: "Test"))
    let bridge = IngestSyncBridge(
        host: TrackingStoreHost(store: store),
        ledgerStore: IngestSyncLedgerStore(directory: dir, fileName: "ledger.json"),
        deviceID: { "phone-1" }
    )
    let runner = IngestSyncRunner(
        transport: transport, bridge: bridge, directory: dir, stateFileName: "state.json",
        enabledStore: enabled, deviceName: "Phone", messages: SyncMessages(appName: "Test"),
        report: { _ in }, catchUp: {}
    )

    let initial = QueueRequestPayload(id: "stable-req-id", url: "https://example.com/a", requestingDevice: "phone-1")
    let submitted = try await runner.submitOrAdopt(initial, lookupExisting: true)
    #expect(submitted.status == .queued)

    // Mac transitions the request to `.running`.
    var running = initial
    running.status = .running
    running.statusDetail = "Working"
    await transport.seed(SyncRecord(
        recordName: initial.recordName,
        recordType: IngestCloud.RecordType.queueRequest,
        fields: IngestSyncCodec.fields(for: running)
    ))

    // Recovery retries submission with the same persisted request id.
    let adopted = try await runner.submitOrAdopt(initial, lookupExisting: true)
    #expect(adopted.id == "stable-req-id")
    #expect(adopted.status == .running)
    #expect(adopted.statusDetail == "Working")
    let allRequests = await transport.allRecords().values.filter {
        $0.recordType == IngestCloud.RecordType.queueRequest
    }
    #expect(allRequests.count == 1)
    #expect(allRequests.first?.fields["status"] == .string(QueueRequestStatus.running.rawValue))
}

@MainActor
@Test func failedLedgerWriteKeepsChangeTokenUnchangedAndRelaunchDeliversTranscript() async throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-ledger-fail-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

    let transport = InMemorySyncTransport()
    let enabled = InMemorySyncEnabledStore(enabled: true)
    let messages = SyncMessages(appName: "Test")
    let dataRoot = dir.appendingPathComponent("data", isDirectory: true)
    let ledgerURL = dir.appendingPathComponent("ledger.json")

    let store1 = ArtifactStore(root: try RightKitAppRoot(root: dataRoot, name: "Test"))
    let host1 = TrackingStoreHost(store: store1)
    let ledgerStore1 = IngestSyncLedgerStore(directory: dir, fileName: "ledger.json")
    #expect(ledgerStore1.isLoaded)
    let bridge1 = IngestSyncBridge(host: host1, ledgerStore: ledgerStore1, deviceID: { "phone-1" })
    let runner1 = IngestSyncRunner(
        transport: transport, bridge: bridge1, directory: dir, stateFileName: "state.json",
        enabledStore: enabled, deviceName: "Phone", messages: messages,
        report: { _ in }, catchUp: {}
    )

    // Initial sync establishes the zone and baseline change token.
    #expect(await runner1.sync().status == .ready)
    let baselineToken = await runner1.snapshot?.changeToken

    // Seed a Mac completion QueueRequest whose transcript has not arrived yet.
    let transcriptID = UUID().uuidString.lowercased()
    let doneRequest = QueueRequestPayload(
        id: "req-ledger-fail",
        url: "https://example.com/clip",
        requestingDevice: "phone-1",
        status: .done,
        itemID: transcriptID,
        executingDevice: "mac-1"
    )
    await transport.seed(SyncRecord(
        recordName: doneRequest.recordName,
        recordType: IngestCloud.RecordType.queueRequest,
        fields: IngestSyncCodec.fields(for: doneRequest)
    ))

    // Fail ONLY the ledger write (state.json remains writable): replace ledger.json with a directory.
    try? FileManager.default.removeItem(at: ledgerURL)
    try FileManager.default.createDirectory(at: ledgerURL, withIntermediateDirectories: false)

    let failedPass = await runner1.sync()
    #expect(failedPass.status == .unavailable(messages.localSaveFailed))
    #expect(ledgerStore1.ledger.requestItem[doneRequest.id] == nil)
    #expect(await runner1.snapshot?.changeToken == baselineToken)

    // Unblock ledger.json and simulate relaunch, then deliver the transcript in the next pass.
    try FileManager.default.removeItem(at: ledgerURL)
    let transcript = TranscriptPayload(
        id: transcriptID,
        title: "Mac Clip",
        text: "Transcribed on Mac",
        source: "https://example.com/clip",
        kind: "reel",
        createdAt: Date(),
        updatedAt: Date(),
        originDeviceID: "mac-1",
        requestID: doneRequest.id
    )
    await transport.seed(SyncRecord(
        recordName: transcript.recordName,
        recordType: IngestCloud.RecordType.transcript,
        fields: IngestSyncCodec.fields(for: transcript)
    ))

    let store2 = ArtifactStore(root: try RightKitAppRoot(root: dataRoot, name: "Test"))
    let host2 = TrackingStoreHost(store: store2)
    let ledgerStore2 = IngestSyncLedgerStore(directory: dir, fileName: "ledger.json")
    let bridge2 = IngestSyncBridge(host: host2, ledgerStore: ledgerStore2, deviceID: { "phone-1" })
    let runner2 = IngestSyncRunner(
        transport: transport, bridge: bridge2, directory: dir, stateFileName: "state.json",
        enabledStore: enabled, deviceName: "Phone", messages: messages,
        report: { _ in }, catchUp: {}
    )

    let recoveredPass = await runner2.sync()
    #expect(recoveredPass.status == .ready)
    #expect(store2.artifacts.count == 1)
    #expect(store2.artifacts.first?.title == "Mac Clip")
    #expect(host2.completedFromMac.count == 1)
    #expect(host2.completedFromMac.first?.requestID == doneRequest.id)
    #expect(host2.completedFromMac.first?.itemID == store2.artifacts.first?.id)
}

@MainActor
@Test func reverseIndexResolvesDuplicatesDeterministicallyAndMapsLibraryInOnePass() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-reverse-index-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

    let dupArtifact = UUID()
    let selfArtifact = UUID()
    let now = Date(timeIntervalSince1970: 5_000)

    var ledger = IngestSyncLedger()
    ledger.items["z-alias"] = .init(artifact: dupArtifact, version: now)
    ledger.items["a-alias"] = .init(artifact: dupArtifact, version: now)
    ledger.items["0000-alias"] = .init(artifact: selfArtifact, version: now)
    ledger.items[selfArtifact.uuidString.lowercased()] = .init(artifact: selfArtifact, version: now)

    let reverse = ledger.artifactToItemID()
    #expect(reverse[dupArtifact] == "a-alias")
    #expect(reverse[selfArtifact] == selfArtifact.uuidString.lowercased())
    #expect(ledger.itemID(forArtifact: dupArtifact) == "a-alias")
    #expect(ledger.itemID(forArtifact: selfArtifact) == selfArtifact.uuidString.lowercased())

    // Populate a 200-item library (half pre-mapped, half newly mapped) and verify localTranscripts() maps all cleanly.
    let store = ArtifactStore(root: try RightKitAppRoot(root: dir.appendingPathComponent("data"), name: "Test"))
    let host = TrackingStoreHost(store: store)
    let ledgerStore = IngestSyncLedgerStore(directory: dir, fileName: "ledger.json")
    var savedArtifacts: [Artifact] = []
    for i in 0..<200 {
        let artifact = try store.save(
            outcome: JobOutcome(title: "Item \(i)", text: "Body \(i)", kind: .text, sourceInput: "src-\(i)"),
            job: Job(input: "src-\(i)", kind: .text)
        )
        savedArtifacts.append(artifact)
    }
    try ledgerStore.mutate { state in
        for i in 0..<100 {
            state.items["pre-\(String(format: "%03d", i))"] = .init(
                artifact: savedArtifacts[i].id,
                version: savedArtifacts[i].createdAt
            )
        }
    }

    let bridge = IngestSyncBridge(host: host, ledgerStore: ledgerStore, deviceID: { "phone-1" })
    let entries = try bridge.localTranscripts()
    #expect(entries.count == 200)

    let mappedBySource = Dictionary(uniqueKeysWithValues: entries.map { entry -> (String, String) in
        guard case let .localTranscript(payload, _) = entry else { return ("", "") }
        return (payload.source, payload.id)
    })
    for i in 0..<100 {
        #expect(mappedBySource["src-\(i)"] == "pre-\(String(format: "%03d", i))")
    }
    for i in 100..<200 {
        #expect(mappedBySource["src-\(i)"] == savedArtifacts[i].id.uuidString.lowercased())
    }
    #expect(ledgerStore.ledger.items.count == 200)
}

@MainActor
@Test func transcriptsSavedBeforeAFailureAreNotSavedTwice() throws {
    let dir = FileManager.default.temporaryDirectory
        .appendingPathComponent("rk-partial-apply-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: dir) }
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

    let store = ArtifactStore(root: try RightKitAppRoot(root: dir.appendingPathComponent("data"), name: "Test"))
    let host = TrackingStoreHost(store: store)
    let bridge = IngestSyncBridge(
        host: host,
        ledgerStore: IngestSyncLedgerStore(directory: dir, fileName: "ledger.json"),
        deviceID: { "phone-1" }
    )
    // Ids that are not UUIDs, so only the ledger can say they are here.
    let now = Date(timeIntervalSince1970: 5_000)
    let items = ["mac-1", "mac-2"].map { id in
        SyncItem.transcript(TranscriptPayload(
            id: id, title: id, text: "Body", source: "src-\(id)", createdAt: now, updatedAt: now, originDeviceID: "mac"
        ))
    }
    host.refusedID = "mac-2"
    #expect(throws: CocoaError.self) { try bridge.apply(upserts: items, deletedIDs: []) }
    #expect(store.artifacts.count == 1)

    host.refusedID = nil
    try bridge.apply(upserts: items, deletedIDs: [])
    #expect(store.artifacts.count == 2)
}
