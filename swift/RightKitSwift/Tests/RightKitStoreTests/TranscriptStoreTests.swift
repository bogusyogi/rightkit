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
}
