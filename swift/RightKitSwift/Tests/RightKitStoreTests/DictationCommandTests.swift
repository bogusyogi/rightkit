import Foundation
import XCTest
@testable import RightKitStore

final class DictationCommandTests: XCTestCase {
    func testShortcutKindsBecomeTheQueuedActions() {
        XCTAssertEqual(DictationShortcutKind.start.commandAction, .start)
        XCTAssertEqual(DictationShortcutKind.stop.commandAction, .stopAndCopy)
        XCTAssertEqual(DictationShortcutKind.toggle.commandAction, .stopAndCopy)
        XCTAssertEqual(DictationShortcutKind.cancel.commandAction, .cancel)
        XCTAssertNil(DictationShortcutKind.copyLatest.commandAction)
        XCTAssertNil(DictationShortcutKind.openApp.commandAction)
    }

    func testEndedRecordingFailuresReadAsNotRecording() {
        XCTAssertEqual(DictationStopRequestError(.failed(code: "not_recording")), .notRecording)
        XCTAssertEqual(DictationStopRequestError(.failed(code: "session_mismatch")), .notRecording)
        XCTAssertEqual(DictationStopRequestError(.failed(code: "other")), .failed(code: "other"))
        XCTAssertEqual(DictationStopRequestError(.cancelled), .cancelled)
    }

    func testWaiterReturnsOnlyTheAcknowledgedResult() async throws {
        let command = DictationCommand(action: .stopAndCopy, source: "intent", expectedSessionID: "s")
        let resultID = UUID()
        let snapshot = DictationSnapshot(
            revision: 2, sessionID: "s", phase: .ready,
            acknowledgedRequestID: command.requestID, resultID: resultID)
        let text = try await DictationResultWaiter.wait(
            for: command, after: DictationSnapshot(revision: 1),
            readSnapshot: { snapshot },
            readTranscript: { DictationResultRecord(id: $0, sessionID: "s", text: "hello") })
        XCTAssertEqual(text, "hello")
    }
}
