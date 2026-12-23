import Foundation
import XCTest
@testable import RightKitWatchBridge

final class WatchCaptureTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!
    private var documents: URL!

    override func setUpWithError() throws {
        suite = NSTemporaryDirectory() + "watch-capture-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
        documents = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: documents)
    }

    func testRecoveryRequeuesJournalledAudioThenClearsTheJournal() throws {
        let library = WatchCaptureLibrary(defaults: defaults, documents: documents)
        let journal = WatchCaptureJournal(defaults: defaults)
        let present = WatchFinalizationRecord(id: UUID(), fileName: "a.m4a", startedAt: Date(), duration: 3)
        let missing = WatchFinalizationRecord(id: UUID(), fileName: "gone.m4a", startedAt: Date(), duration: 3)
        journal.savePendingFinalization(missing)
        journal.savePendingFinalization(present)
        try Data([1, 2, 3]).write(to: try library.directory().appendingPathComponent("a.m4a"))

        var recordings: [WatchCaptureRecording] = []
        var queued: [UUID] = []
        library.recover(into: &recordings, enqueue: { recording, _ in queued.append(recording.id) },
                        record: { _, _ in })

        XCTAssertEqual(queued, [present.id])
        XCTAssertEqual(recordings.map(\.byteCount), [3])
        XCTAssertEqual(library.load()?.map(\.id), [present.id])
        XCTAssertEqual(journal.loadPendingFinalizations().map(\.id), [missing.id])
        XCTAssertEqual(journal.latestRecordingID(), present.id.uuidString)
    }

    func testLegacyLedgerKeepsDeliveryState() throws {
        struct Legacy: Codable {
            let recording: WatchCaptureRecording
            let fileURL: URL
            let deliveryState: String
        }
        let recording = WatchCaptureRecording(id: UUID(), fileName: "a.m4a", startedAt: Date(),
                                              duration: 2, byteCount: 9)
        let data = try JSONEncoder().encode([Legacy(recording: recording, fileURL: documents,
                                                    deliveryState: "awaitingAcknowledgement")])
        let ledger = WatchCaptureLedger.load(data)
        XCTAssertEqual(ledger.entries.map(\.id), [recording.id.uuidString])
        XCTAssertEqual(ledger.entries.first?.state, .awaitingAcknowledgement)
        XCTAssertEqual(WatchCaptureLedger.snapshot(ledger, lastError: nil).status, .awaitingAcknowledgement(1))
        XCTAssertEqual(WatchCaptureLedger.snapshot(ledger, lastError: "x").status, .failed("x", pending: 1))
    }

    func testTransferMetadataKeys() {
        let recording = WatchCaptureRecording(id: UUID(), fileName: "a.m4a", startedAt: Date(),
                                              duration: 2, byteCount: 9)
        XCTAssertEqual(Set(recording.transferMetadata.keys),
                       ["sourceTag", "id", "startedAt", "duration", "byteCount", "fileName"])
    }

    func testInboxSummaryWithoutStatusIsReady() {
        XCTAssertEqual(WatchInboxSummary(nil), .ready)
    }
}
