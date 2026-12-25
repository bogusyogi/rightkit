import XCTest
@testable import RightKitSystem

@MainActor
final class RightKitWaitingNoticesTests: XCTestCase {
    func testNoticesWaitForThePlaceAndTheOldestIsDropped() async throws {
        let notices = RightKitWaitingNotices<Int>(limit: 2, delay: 0.01)
        var isFree = true
        var shown: [Int] = []
        notices.isFree = { isFree }
        notices.present = { shown.append($0); return true }
        notices.offer(1)
        isFree = false
        for notice in 2...4 { notices.offer(notice) }
        XCTAssertEqual(shown, [1])
        isFree = true
        XCTAssertFalse(notices.showNow(5))
        notices.placeFreed()
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(shown, [1, 3])
    }

    func testAHoldEndsWithItsLastReasonOneTurnLater() async throws {
        let hold = RightKitHold()
        var told: [Bool] = []
        hold.observe { told.append($0) }
        hold["a"] += 1
        hold["b"] = 1
        hold["a"] -= 1
        XCTAssertEqual(told, [true])
        hold["b"] = 0
        XCTAssertTrue(hold.isHeld)
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(told, [true, false])
    }
}
