import XCTest
@testable import RightKitStore

final class TranscriptStoreTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root)
    }

    private func library() -> TranscriptFileLibrary {
        TranscriptFileLibrary(configuration: TranscriptLibraryConfiguration(
            directory: root, fileName: "TranscriptLibrary.json", audioDirectoryName: "Audio",
            defaultSource: "phone", didMutate: Notification.Name("test.did-mutate"), markdownTitle: "History",
            dedupeDoneKey: "test.dedupe", dedupeSource: "Watch", deviceID: { "this-device" }
        ))
    }

    /// The on-disk shape written by earlier app releases, including a record without an origin.
    func testDecodesExistingLibraryFile() throws {
        let json = """
        [{"id":"11111111-1111-1111-1111-111111111111","text":"Hello","rawText":"hello",
          "createdAt":"2026-01-02T03:04:05Z","updatedAt":"2026-01-02T03:04:06Z","source":"iPhone",
          "audioRelativePath":"Audio/a.wav","tags":["work"],"metadata":{"importState":"completed"}}]
        """
        try Data(json.utf8).write(to: root.appendingPathComponent("TranscriptLibrary.json"))
        let record = try XCTUnwrap(library().all().first)
        XCTAssertEqual(record.rawText, "hello")
        XCTAssertEqual(record.audioRelativePath, "Audio/a.wav")
        XCTAssertNil(record.folder)
        XCTAssertNil(record.originDeviceID)
    }

    func testUnreadableFileIsNeverOverwritten() throws {
        let file = root.appendingPathComponent("TranscriptLibrary.json")
        try Data("not json".utf8).write(to: file)
        XCTAssertThrowsError(try library().upsert(text: "new"))
        XCTAssertEqual(try Data(contentsOf: file), Data("not json".utf8))
    }

    func testImportKeepsNewerLocalCopy() throws {
        let store = library()
        let saved = try store.upsert(text: "local")
        var older = saved
        older.text = "older"
        older.updatedAt = saved.updatedAt.addingTimeInterval(-100)
        XCTAssertEqual(try store.importJSON(store.exportJSON([older])), 1)
        XCTAssertEqual(store.all().first?.text, "local")
    }

    func testZipHasLocalHeaderAndEndRecord() throws {
        let zip = StoredZIPArchive.make(entries: [("a.txt", Data("a".utf8))])
        XCTAssertEqual(Array(zip.prefix(4)), [0x50, 0x4b, 0x03, 0x04])
        XCTAssertEqual(Array(zip.suffix(22).prefix(4)), [0x50, 0x4b, 0x05, 0x06])
    }

    @MainActor
    func testClearAllRemovesNothingWhenTheLedgerCannotRecordIt() throws {
        let json = """
        [{"id":"11111111-1111-1111-1111-111111111111","text":"Hello","rawText":"hello",
          "createdAt":"2026-01-02T03:04:05Z","updatedAt":"2026-01-02T03:04:06Z","source":"iPhone",
          "audioRelativePath":null,"tags":[],"metadata":{}}]
        """
        try Data(json.utf8).write(to: root.appendingPathComponent("TranscriptLibrary.json"))
        let library = library()
        let ledger = TranscriptLedger(defaults: nil, configuration: TranscriptLedgerConfiguration(
            appGroup: "test.\(UUID().uuidString)", lockName: "test.lock",
            keys: TranscriptLedgerKeys(
                cloudScope: "cloudScope",
                tombstones: "tombstones",
                aliases: "aliases",
                pendingCloudDeletionIDs: "pendingCloudDeletionIDs",
                mutationEpoch: "mutationEpoch",
                latestTranscript: "latestTranscript",
                latestRawTranscript: "latestRawTranscript",
                latestSessionID: "latestSessionID",
                latestRecordID: "latestRecordID",
                recentRawTranscripts: "recentRawTranscripts",
                recentRecords: "recentRecords",
                selectedPolishMode: "selectedPolishMode",
                advancedCleanupEnabled: "advancedCleanupEnabled",
                aiPolishEnabled: "aiPolishEnabled"
            ),
            maxRecentTranscripts: 5, polish: { raw, _, _ in raw }
        ))
        let history = TranscriptHistory(
            ledger: ledger, library: library, sources: TranscriptHistorySources(local: "phone", sessionPrefixes: [])
        )
        XCTAssertNil(history.clearAll(visible: [], onHydrating: { _ in }))
        XCTAssertEqual(library.all().count, 1)
        XCTAssertEqual(history.remove([], onHydrating: { _ in }), .nothing)
        XCTAssertEqual(history.remove([UUID()], onHydrating: { _ in }), .failed(requested: 1, persisted: 0))
        XCTAssertEqual(library.all().count, 1)
    }

    /// A watch recording arrives late with its older start time: it is the latest save, not the
    /// newest record.
    func testLatestTextStaysWithTheRecordItWasSavedWith() throws {
        let suite = "rk-ledger-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let phone = TranscriptLedgerRecord(rawText: "phone", createdAt: Date(timeIntervalSince1970: 2000))
        let watch = TranscriptLedgerRecord(rawText: "watch", createdAt: Date(timeIntervalSince1970: 1000))
        defaults.set(try JSONEncoder().encode([phone, watch]), forKey: "recentRecords")
        defaults.set("watch, polished", forKey: "latestTranscript")
        defaults.set(watch.id.uuidString, forKey: "latestRecordID")
        let ledger = TranscriptLedger(defaults: defaults, configuration: TranscriptLedgerConfiguration(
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
        XCTAssertEqual(ledger.displayTranscripts, ["phone", "watch, polished"])
        XCTAssertEqual(ledger.displayTranscriptRecord(id: phone.id)?.text, "phone")
        XCTAssertEqual(ledger.displayTranscriptRecord(id: watch.id)?.text, "watch, polished")
    }

    func testLedgerModelsDecodeExistingDefaultsData() throws {
        let record = """
        {"id":"11111111-1111-1111-1111-111111111111","rawText":"hi","createdAt":700000000,"engine":"local_model"}
        """
        XCTAssertEqual(try JSONDecoder().decode(TranscriptLedgerRecord.self, from: Data(record.utf8)).engine, .localModel)
        let tombstone = """
        {"id":"11111111-1111-1111-1111-111111111111","deletedAt":700000000,"remoteRecordNames":["a"]}
        """
        XCTAssertEqual(try JSONDecoder().decode(TranscriptTombstone.self, from: Data(tombstone.utf8)).remoteRecordNames, ["a"])
    }

    func testSynchronousMutationObserverCanReadLibraryWithoutDeadlock() throws {
        final class ObservedCounts: @unchecked Sendable {
            private let lock = NSLock()
            private var values: [Int] = []
            func append(_ count: Int) { lock.withLock { values.append(count) } }
            var all: [Int] { lock.withLock { values } }
        }

        let store = library()
        let notified = expectation(description: "inline observer read updated library without deadlock")
        notified.expectedFulfillmentCount = 6

        let observedCounts = ObservedCounts()
        let observer = NotificationCenter.default.addObserver(
            forName: store.configuration.didMutate,
            object: nil,
            queue: nil
        ) { _ in
            observedCounts.append(store.all().count)
            notified.fulfill()
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        let first = try store.upsert(text: "one")
        XCTAssertTrue(store.update(first.id) { $0.text = "one-edited" })
        let batch = store.upsertBatch([
            .init(id: UUID(), text: "two"),
            .init(id: UUID(), text: "three"),
        ])
        XCTAssertEqual(batch.count, 2)
        XCTAssertTrue(store.remove(first.id))
        XCTAssertTrue(store.removeBatch(Set(batch.map(\.id))))
        XCTAssertTrue(store.replaceAll([first]))

        wait(for: [notified], timeout: 2.0)
        XCTAssertEqual(observedCounts.all, [1, 1, 3, 2, 0, 1])
    }

    func testExternalAudioFilesWithSameBasenameKeepDistinctRecordSpecificCopies() throws {
        let store = library()
        let dirA = root.appendingPathComponent("ext-a", isDirectory: true)
        let dirB = root.appendingPathComponent("ext-b", isDirectory: true)
        try FileManager.default.createDirectory(at: dirA, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: dirB, withIntermediateDirectories: true)

        let audioA = dirA.appendingPathComponent("recording.m4a")
        let audioB = dirB.appendingPathComponent("recording.m4a")
        let bytesA = Data("first-recording-bytes".utf8)
        let bytesB = Data("second-recording-bytes".utf8)
        try bytesA.write(to: audioA)
        try bytesB.write(to: audioB)

        let recordA = try store.upsert(text: "first", audioURL: audioA)
        let recordB = try store.upsert(text: "second", audioURL: audioB)

        XCTAssertEqual(recordA.audioRelativePath, "Audio/\(recordA.id.uuidString)-recording.m4a")
        XCTAssertEqual(recordB.audioRelativePath, "Audio/\(recordB.id.uuidString)-recording.m4a")
        XCTAssertNotEqual(recordA.audioRelativePath, recordB.audioRelativePath)

        let urlA = try XCTUnwrap(store.audioURL(for: recordA))
        let urlB = try XCTUnwrap(store.audioURL(for: recordB))
        XCTAssertEqual(try Data(contentsOf: urlA), bytesA)
        XCTAssertEqual(try Data(contentsOf: urlB), bytesB)
    }

    func testExternalAudioCopyFailureAndMetadataSaveFailureCleanUpStagedAudio() throws {
        let store = library()
        let missing = root.appendingPathComponent("does-not-exist.m4a")
        XCTAssertThrowsError(try store.upsert(text: "missing audio", audioURL: missing)) { error in
            XCTAssertEqual(error as? TranscriptLibraryError, .writeFailed)
        }
        XCTAssertTrue(store.all().isEmpty)

        // Stage a valid external audio file, but force the library metadata write to fail by
        // placing a directory at the temporary save path (`TranscriptLibrary.json.tmp`).
        let source = root.appendingPathComponent("valid.m4a")
        try Data("audio-payload".utf8).write(to: source)
        let tempSavePath = root.appendingPathComponent("TranscriptLibrary.json.tmp")
        try FileManager.default.createDirectory(at: tempSavePath, withIntermediateDirectories: true)

        XCTAssertThrowsError(try store.upsert(text: "will fail save", audioURL: source)) { error in
            XCTAssertEqual(error as? TranscriptLibraryError, .writeFailed)
        }
        XCTAssertTrue(store.all().isEmpty)

        let audioDir = root.appendingPathComponent("Audio", isDirectory: true)
        let stagedFiles = (try? FileManager.default.contentsOfDirectory(atPath: audioDir.path)) ?? []
        XCTAssertTrue(stagedFiles.isEmpty, "newly copied audio must be removed when metadata save fails")
    }
}
