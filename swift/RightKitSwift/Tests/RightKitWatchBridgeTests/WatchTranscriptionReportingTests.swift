import XCTest
@testable import RightKitWatchBridge

final class WatchTranscriptionReportingTests: XCTestCase {
    private let messages = WatchTranscriptionMessages(processed: "done", noSpeech: "silent", missingAudio: "gone", failed: "failed")

    private func notice(_ outcome: WatchTranscriptionOutcome<WatchPreparedTranscript<String>>) -> WatchTranscriptionNotice? {
        WatchTranscriptionNotice(outcome, messages: messages)
    }

    func testOutcomesMapToWatchResults() {
        XCTAssertNil(notice(.deferred("a", error: "x", waitingForModel: true)))
        XCTAssertNil(notice(.deferred("a", error: "x", waitingForModel: false))?.lastError)
        XCTAssertEqual(notice(.terminal("a", reason: "missing_audio"))?.message, "gone")
        XCTAssertEqual(notice(.noSpeech("a"))?.lastError, "silent")
        XCTAssertEqual(notice(.processed("a", nil, modelWaitMS: 0, totalMS: 0))?.succeeded, true)
    }
}
