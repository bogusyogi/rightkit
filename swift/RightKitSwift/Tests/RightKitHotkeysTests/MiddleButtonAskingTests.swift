#if os(macOS)
import XCTest
@testable import RightKitHotkeys

final class MiddleButtonAskingTests: XCTestCase {
    func testTheQuestionIsPutOnlyWhileOnAndUnanswered() {
        typealias Choice = RightKitMiddleButtonConflict.Choice
        XCTAssertEqual(Choice.ask.asking(enabled: true) { false }, .standDown)
        XCTAssertNil(Choice.ask.asking(enabled: false) { true })
        XCTAssertNil(Choice.override.asking(enabled: true) { true })
        XCTAssertTrue(Choice.ask.listens(enabled: true))
        XCTAssertFalse(Choice.standDown.listens(enabled: true))
        XCTAssertFalse(Choice.override.listens(enabled: false))
    }
}
#endif
