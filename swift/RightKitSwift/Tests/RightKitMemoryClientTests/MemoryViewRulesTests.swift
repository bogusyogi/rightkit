import XCTest
@testable import RightKitMemoryClient

final class MemoryViewRulesTests: XCTestCase {
    func testReviewChoicesKeepTheirWireWords() {
        for word in ["keep", "correct", "drop", "later"] {
            XCTAssertEqual(MemoryReviewChoice(wire: word).wire, word)
        }
        XCTAssertEqual(MemoryReviewChoice(wire: "later"), .other("later"))
    }

    func testAMissingCountIsAnUnreadStoreNotZero() {
        XCTAssertEqual(MemoryOpenConditions(count: 0, error: nil), .open(0))
        XCTAssertEqual(MemoryOpenConditions(count: nil, error: "locked"), .unreadable(error: "locked"))
    }
}
