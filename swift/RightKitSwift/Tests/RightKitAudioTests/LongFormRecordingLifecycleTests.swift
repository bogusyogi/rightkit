import Foundation
import XCTest
@testable import RightKitAudio

private final class FakeSamples: RecordingSampleSource, @unchecked Sendable {
    var all: [Float] = Array(repeating: 0.1, count: 3_200)
    var sampleCount: Int { all.count }
    func samples(from index: Int) -> [Float] { Array(all[index...]) }
}

@MainActor
final class LongFormRecordingLifecycleTests: XCTestCase {
    private var root: URL!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: root)
    }

    func testCheckpointThenFinishSealsEverySample() async throws {
        let store = RecordingCheckpointStore(root: root)
        let lifecycle = LongFormRecordingLifecycle(store: store)
        let capture = FakeSamples()
        lifecycle.start(sessionID: "s", capture: capture)
        lifecycle.checkpoint(capture: capture, sessionID: "s")
        capture.all += Array(repeating: 0.2, count: 1_600)
        await lifecycle.finish(samples: capture.all)
        let manifest = try store.load(sessionID: "s")
        XCTAssertTrue(manifest.isComplete)
        XCTAssertEqual(manifest.chunks.map(\.sampleCount), [3_200, 1_600])
        XCTAssertTrue(lifecycle.activeSessionIDs.isEmpty)
    }

    func testUnsealedJournalStaysRecoverableUntilSealed() async {
        let store = RecordingCheckpointStore(root: root)
        let lifecycle = LongFormRecordingLifecycle(store: store)
        let capture = FakeSamples()
        lifecycle.start(sessionID: "s", capture: capture)
        await lifecycle.finish(samples: capture.all, seal: false)
        XCTAssertEqual(store.recoverable().map(\.sessionID), ["s"])
        await lifecycle.finish(samples: capture.all)
        XCTAssertTrue(store.recoverable().isEmpty)
    }

    func testCancelRemovesTheJournal() async {
        let store = RecordingCheckpointStore(root: root)
        let lifecycle = LongFormRecordingLifecycle(store: store)
        lifecycle.start(sessionID: "s", capture: FakeSamples())
        lifecycle.cancel()
        await lifecycle.drain()
        XCTAssertThrowsError(try store.load(sessionID: "s"))
    }

    func testInterruptedJournalSurvivesUntilAudioIsSaved() async {
        let store = RecordingCheckpointStore(root: root)
        let lifecycle = LongFormRecordingLifecycle(store: store)
        let capture = FakeSamples()
        lifecycle.start(sessionID: "s", capture: capture)
        lifecycle.checkpoint(capture: capture, sessionID: "s")
        await lifecycle.drain()

        XCTAssertNil(store.recoverInterrupted(excluding: ["s"]) { _, _ in
            XCTFail("an active session is not recovered")
            return nil
        })
        XCTAssertNil(store.recoverInterrupted(excluding: []) { _, _ in nil })
        XCTAssertEqual(store.recoverable().count, 1)
        let saved = URL(fileURLWithPath: "/saved")
        XCTAssertEqual(store.recoverInterrupted(excluding: []) { samples, _ in
            XCTAssertEqual(samples.count, 3_200)
            return saved
        }, saved)
        XCTAssertTrue(store.recoverable().isEmpty)
    }
}
