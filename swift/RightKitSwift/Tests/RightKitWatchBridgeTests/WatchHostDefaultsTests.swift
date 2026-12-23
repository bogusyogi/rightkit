import XCTest
@testable import RightKitWatchBridge

final class WatchHostDefaultsTests: XCTestCase {
    func testReceiptTraceNames() {
        let queued = WatchRecordingReceiptEvent.queued(kind: .acknowledgement, recordingID: "r", immediateAttempted: true)
        XCTAssertEqual(queued.trace(prefix: "watch_recording").name, "watch_recording_ack_queued")
        let failed = WatchRecordingReceiptEvent.immediateFailed(kind: .rollback, recordingID: "r", error: "e")
        XCTAssertEqual(failed.trace(prefix: "watch_recording").name, "watch_recording_rollback_immediate_failed")
    }

    func testRollbackReason() {
        XCTAssertEqual(
            WatchRecordingStorageError.rollbackReason(for: WatchRecordingStorageError.invalidDuration, tooLong: "long"),
            "long")
        XCTAssertNotEqual(
            WatchRecordingStorageError.rollbackReason(for: WatchRecordingStorageError.persistence, tooLong: "long"),
            "long")
    }

    func testFooterShowsTheMostUrgentThing() {
        func resolve(_ error: String?, _ recovery: String?, pending: Int, recording: Bool) -> WatchRecorderFooterContent {
            WatchRecorderFooterContent.resolve(
                error: error, recovery: recovery, result: nil, pendingCount: pending,
                transferStatus: .idle, isRecording: recording)
        }
        XCTAssertEqual(resolve("e", "w", pending: 1, recording: true), .error("e"))
        XCTAssertEqual(resolve(nil, "w", pending: 1, recording: true), .recovery("w"))
        XCTAssertEqual(resolve(nil, nil, pending: 1, recording: true), .transfer)
        XCTAssertEqual(resolve(nil, nil, pending: 0, recording: true), .recording)
        XCTAssertEqual(resolve(nil, nil, pending: 0, recording: false), .idle)
    }

    func testWidgetLabel() {
        func label(_ recording: Bool, _ pending: Int) -> String {
            WatchRecordWidgetState.label(
                isRecording: recording, pendingCount: pending,
                recording: "Recording", waiting: { "\($0) waiting" }, idle: "Record")
        }
        XCTAssertEqual(label(true, 2), "Recording")
        XCTAssertEqual(label(false, 2), "2 waiting")
        XCTAssertEqual(label(false, 0), "Record")
        XCTAssertNil(WatchRecordWidgetState(nil).relevance)
    }
}
