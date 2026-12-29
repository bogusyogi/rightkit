import Foundation
import RightKitCloudSync
import RightKitFS
import Testing
@testable import RightKitIngest
@testable import RightKitIngestSync

private func configuration() -> IngestConfiguration {
    IngestConfiguration(
        sharedModelGroupID: "group.invalid", sharedModelSubpath: "models", modelDirectoryName: "model",
        requiredModelEntries: [], localModelRoot: FileManager.default.temporaryDirectory,
        isAllowedURL: { _ in false }, record: { _, _ in }, text: { "\($0)" }
    )
}

@Test @MainActor func aTranscriptOfTheRemovedAppleEngineStillLoads() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let id = UUID()
    let entry = folder.appendingPathComponent("artifacts/\(id.uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: entry, withIntermediateDirectories: true)
    let record = """
        {"asrEngine":"apple","createdAt":"2026-10-01T10:00:00Z","id":"\(id.uuidString)","kind":"local_file",\
        "sourceInput":"a.m4a","title":"Talk"}
        """
    try Data(record.utf8).write(to: entry.appendingPathComponent("artifact.json"))
    try Data("words".utf8).write(to: entry.appendingPathComponent("text.txt"))

    let store = ArtifactStore(root: try RightKitAppRoot(root: folder, name: "Test"))
    #expect(store.loadState == .loaded)
    let artifact = try #require(store.artifact(id: id))
    #expect(artifact.asrEngine == .apple)
    #expect(store.text(for: artifact) == "words")
}

@Test func speechWithoutTheModelSaysSo() async {
    await #expect(throws: IngestError(reason: .speechModelMissing, message: "speechModelMissing")) {
        _ = try await MediaTranscriber.extract(
            fileURL: URL(fileURLWithPath: "/a.m4a"), context: JobContext(parakeetModel: nil), configuration: configuration()
        )
    }
}

// QueueStore is the phone's queue.
#if canImport(UIKit) && !os(watchOS)
@Test @MainActor func aSharedFileWithALongNameIsStoredAndReportedSo() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }
    let source = folder.appendingPathComponent("staged.m4a")
    try Data("audio".utf8).write(to: source)

    #expect(store.addImportedFile(at: source, originalName: String(repeating: "n", count: 240) + ".m4a"))
    #expect(store.jobs.first?.importedFileName?.hasSuffix(".m4a") == true)
    #expect(!store.addImportedFile(at: folder.appendingPathComponent("gone.m4a")))
}

@Test @MainActor func aSharedFileTheQueueCannotStoreLeavesNothingBehind() throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }
    let source = folder.appendingPathComponent("staged.m4a")
    try Data("audio".utf8).write(to: source)
    // A folder where queue.json belongs makes every write of the queue fail.
    try FileManager.default.createDirectory(at: store.queueFileURL, withIntermediateDirectories: true)

    #expect(!store.addImportedFile(at: source))
    #expect(!store.addImportedFile(at: source))
    #expect(store.jobs.isEmpty)
    #expect(try FileManager.default.contentsOfDirectory(atPath: store.importsDirectory.path).isEmpty)
    #expect(FileManager.default.fileExists(atPath: source.path))
}

@MainActor
private final class MainActorSignal {
    private var signaled = false
    private var waiter: CheckedContinuation<Void, Never>?

    func signal() {
        signaled = true
        waiter?.resume()
        waiter = nil
    }

    func wait() async {
        if signaled { return }
        await withCheckedContinuation { continuation in
            waiter = continuation
        }
    }
}

@Test @MainActor func cancelDuringMacDispatchKeepsCancelledAndCancelsRemoteRequest() async throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }

    var cancelledRequests: [String] = []
    let dispatchEntered = MainActorSignal()
    var resumeDispatch: CheckedContinuation<MacDispatchOutcome, Never>?
    var dispatchedRequestID: String?

    store.macCancelHandler = { cancelledRequests.append($0) }
    store.macDispatcher = { job in
        dispatchedRequestID = job.macRequestID
        dispatchEntered.signal()
        return await withCheckedContinuation { continuation in
            resumeDispatch = continuation
        }
    }

    #expect(store.add(input: "https://www.tiktok.com/@user/video/123"))
    await dispatchEntered.wait()

    let jobID = try #require(store.jobs.first?.id)
    let persistedRequestID = try #require(dispatchedRequestID)
    store.cancel(jobID)
    #expect(store.jobs.first?.stage == .cancelled)

    resumeDispatch?.resume(returning: .queued(requestID: persistedRequestID))
    resumeDispatch = nil
    for _ in 0..<20 where cancelledRequests.isEmpty {
        await Task.yield()
    }

    #expect(store.jobs.first?.stage == .cancelled)
    #expect(cancelledRequests == [persistedRequestID])
}

@Test @MainActor func removeDuringMacDispatchDoesNotRestoreAndCancelsRemoteRequest() async throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let store = QueueStore(root: root, artifacts: ArtifactStore(root: root), configuration: configuration()) { _ in nil }

    var cancelledRequests: [String] = []
    let dispatchEntered = MainActorSignal()
    var resumeDispatch: CheckedContinuation<MacDispatchOutcome, Never>?
    var dispatchedRequestID: String?

    store.macCancelHandler = { cancelledRequests.append($0) }
    store.macDispatcher = { job in
        dispatchedRequestID = job.macRequestID
        dispatchEntered.signal()
        return await withCheckedContinuation { continuation in
            resumeDispatch = continuation
        }
    }

    #expect(store.add(input: "https://www.tiktok.com/@user/video/456"))
    await dispatchEntered.wait()

    let jobID = try #require(store.jobs.first?.id)
    let persistedRequestID = try #require(dispatchedRequestID)
    store.remove(jobID)
    #expect(store.jobs.isEmpty)

    resumeDispatch?.resume(returning: .queued(requestID: persistedRequestID))
    resumeDispatch = nil
    for _ in 0..<20 where cancelledRequests.isEmpty {
        await Task.yield()
    }

    #expect(store.jobs.isEmpty)
    #expect(cancelledRequests == [persistedRequestID])
}

@Test @MainActor func restartAfterRemoteAcceptanceReusesPersistedRequestIDWithoutDuplicate() async throws {
    let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    let root = try RightKitAppRoot(root: folder, name: "Test")
    let artifacts = ArtifactStore(root: root)
    let transport = InMemorySyncTransport()
    let enabled = InMemorySyncEnabledStore(enabled: true)
    let syncDir = folder.appendingPathComponent("sync", isDirectory: true)
    try FileManager.default.createDirectory(at: syncDir, withIntermediateDirectories: true)

    let firstStore = QueueStore(root: root, artifacts: artifacts, configuration: configuration()) { _ in nil }
    let host1 = IngestStoreSyncHost(artifacts: artifacts, queue: firstStore) { "\($0)" }
    let runner1 = IngestSyncRunner(
        transport: transport,
        bridge: IngestSyncBridge(
            host: host1,
            ledgerStore: IngestSyncLedgerStore(directory: syncDir, fileName: "ledger.json"),
            deviceID: { "phone-1" }
        ),
        directory: syncDir,
        stateFileName: "state.json",
        enabledStore: enabled,
        deviceName: "Phone",
        messages: SyncMessages(appName: "Test"),
        report: { _ in },
        catchUp: {}
    )

    // First launch: QueueStore persists `macRequestID` before calling dispatcher; remote submit succeeds.
    // Capture queue.json right before `replace(job)` can mark it `.queuedOnMac` (simulating a crash right
    // after remote acceptance).
    var firstSubmittedID: String?
    var preReplaceSnapshot: Data?
    let firstDone = MainActorSignal()
    firstStore.macDispatcher = { job in
        let requestID = job.macRequestID
        firstSubmittedID = requestID
        preReplaceSnapshot = try? Data(contentsOf: firstStore.queueFileURL)
        let payload = MacRouting.request(id: requestID, input: job.input, createdAt: job.createdAt, deviceID: "phone-1")
        _ = try? await runner1.submitOrAdopt(payload, lookupExisting: requestID != nil)
        firstDone.signal()
        return .queued(requestID: payload.id)
    }

    #expect(firstStore.add(input: "https://www.tiktok.com/@user/video/789"))
    await firstDone.wait()
    for _ in 0..<20 where firstStore.jobs.first?.stage != .queuedOnMac {
        await Task.yield()
    }

    let expectedRequestID = try #require(firstSubmittedID)
    let preReplace = try #require(preReplaceSnapshot)
    // Restore the pre-replace queue.json (still `.queued` on disk, with persisted `macRequestID`).
    try preReplace.write(to: firstStore.queueFileURL, options: .atomic)

    // Mac picks up the request and marks it `.running` before the phone relaunches.
    let recordName = QueueRequestPayload.recordName(forID: expectedRequestID)
    let macUpdate = try await transport.save([
        SyncRecordWrite(
            recordName: recordName,
            recordType: IngestCloud.RecordType.queueRequest,
            fields: ["status": .string(QueueRequestStatus.running.rawValue), "statusDetail": .string("Transcribing")]
        )
    ])
    #expect(macUpdate[recordName] == .saved)

    // Relaunch QueueStore from the pre-replace queue.json (job is still `.queued`, with `macRequestID` preserved).
    let relaunchedStore = QueueStore(root: root, artifacts: artifacts, configuration: configuration()) { _ in nil }
    let host2 = IngestStoreSyncHost(artifacts: artifacts, queue: relaunchedStore) { "\($0)" }
    let runner2 = IngestSyncRunner(
        transport: transport,
        bridge: IngestSyncBridge(
            host: host2,
            ledgerStore: IngestSyncLedgerStore(directory: syncDir, fileName: "ledger.json"),
            deviceID: { "phone-1" }
        ),
        directory: syncDir,
        stateFileName: "state.json",
        enabledStore: enabled,
        deviceName: "Phone",
        messages: SyncMessages(appName: "Test"),
        report: { _ in },
        catchUp: {}
    )
    var adoptedStatus: QueueRequestStatus?
    let secondDone = MainActorSignal()
    relaunchedStore.macDispatcher = { job in
        let payload = MacRouting.request(id: job.macRequestID, input: job.input, createdAt: job.createdAt, deviceID: "phone-1")
        let resolved = (try? await runner2.submitOrAdopt(payload, lookupExisting: job.macRequestID != nil)) ?? payload
        adoptedStatus = resolved.status
        secondDone.signal()
        return .queued(requestID: resolved.id)
    }

    await secondDone.wait()
    for _ in 0..<20 where relaunchedStore.jobs.first?.stage != .queuedOnMac {
        await Task.yield()
    }

    let queueRecords = await transport.allRecords().values.filter {
        $0.recordType == IngestCloud.RecordType.queueRequest
    }
    #expect(queueRecords.count == 1)
    #expect(queueRecords.first?.recordName == recordName)
    #expect(queueRecords.first?.fields["status"] == .string(QueueRequestStatus.running.rawValue))
    #expect(adoptedStatus == .running)
    #expect(relaunchedStore.jobs.first?.macRequestID == expectedRequestID)
}
#endif
