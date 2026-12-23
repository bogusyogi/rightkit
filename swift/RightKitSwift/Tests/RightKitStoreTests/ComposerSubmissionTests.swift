import XCTest
@testable import RightKitStore

final class ComposerSubmissionTests: XCTestCase {
    func testOnlyAnIdleNonBlankDraftCanBeSent() {
        XCTAssertTrue(ComposerSubmission.canSend(" hi "))
        XCTAssertFalse(ComposerSubmission.canSend(" \n "))
        XCTAssertFalse(ComposerSubmission.canSend("hi", isBusy: true))
    }

    func testAppendingSeparatesWithOneSpaceWhenNeeded() {
        XCTAssertEqual(ComposerSubmission.appending("b", to: ""), "b")
        XCTAssertEqual(ComposerSubmission.appending("b", to: "a"), "a b")
        XCTAssertEqual(ComposerSubmission.appending("b", to: "a\n"), "a\nb")
    }

    @MainActor
    func testOutgoingTextIsTrimmedThenExpanded() {
        XCTAssertNil(ComposerSubmission.outgoingText("  "))
        XCTAssertEqual(ComposerSubmission.outgoingText(" /x "), "/x")
        XCTAssertEqual(ComposerSubmission.outgoingText(" /x ", expand: { $0 == "/x" ? "expanded" : nil }), "expanded")
    }
}
