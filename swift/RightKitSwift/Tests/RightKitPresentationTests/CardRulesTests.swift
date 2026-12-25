import XCTest
@testable import RightKitPresentation

final class CardRulesTests: XCTestCase {
    func testWrappedLinesAreClampedToTheLimit() {
        XCTAssertEqual(WrappedLines.count("", limit: 4, lineHeight: 10) { _ in 90 }, 0)
        XCTAssertEqual(WrappedLines.count("a", limit: 4, lineHeight: 10) { _ in 0 }, 1)
        XCTAssertEqual(WrappedLines.count("a", limit: 4, lineHeight: 10) { _ in 20.4 }, 2)
        XCTAssertEqual(WrappedLines.count("a", limit: 4, lineHeight: 10) { _ in 90 }, 4)
    }

    func testTextIsBoundedBeforeItIsMeasured() {
        var measured = 0
        _ = WrappedLines.count(String(repeating: "a", count: 1000), limit: 2, lineHeight: 10) {
            measured = $0.count
            return 10
        }
        XCTAssertEqual(measured, 161)
    }

    func testWorkWithNothingToDoAboutItCannotBeClosed() {
        XCTAssertFalse(CardClosing.canClose(isWorking: true, hasAction: false))
        XCTAssertTrue(CardClosing.canClose(isWorking: true, hasAction: true))
        XCTAssertTrue(CardClosing.canClose(isWorking: false, hasAction: false))
    }
}
