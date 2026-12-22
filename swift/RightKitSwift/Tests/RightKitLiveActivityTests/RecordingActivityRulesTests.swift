import XCTest
@testable import RightKitLiveActivity

final class RecordingActivityRulesTests: XCTestCase {
    func testRecordingLifecycleAllowsResultsAndRestart() {
        var machine = ActivityLifecycle(rules: RecordingActivityPhase.lifecycleRules)
        XCTAssertTrue(machine.begin(sessionID: "a"))
        XCTAssertFalse(machine.transition(to: .ready, sessionID: "a"))
        XCTAssertTrue(machine.transition(to: .processing, sessionID: "a"))
        XCTAssertTrue(machine.transition(to: .ready, sessionID: "a"))
        XCTAssertTrue(machine.begin(sessionID: "b"))
    }

    func testPreviewCollapsesWhitespaceAndTruncates() {
        XCTAssertEqual(RecordingResultPreview.text(" a \n b "), "a b")
        XCTAssertNil(RecordingResultPreview.text("  "))
        XCTAssertEqual(RecordingResultPreview.text(String(repeating: "x", count: 200))?.count, 140)
    }
}
