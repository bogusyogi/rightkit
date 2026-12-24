import XCTest
@testable import RightKitOverlay

final class ShrinkingBarTests: XCTestCase {
    func testShrinksToThePinnedCell() {
        let bar = RightKitShrinkingBar(isAllowed: true, wantsShrunk: true)
        XCTAssertEqual(bar.shown(of: [1, 2, 3]) { $0 == 2 }, [2])
        XCTAssertEqual(bar.shown(of: [1, 3]) { $0 == 2 }, [1, 3])
        XCTAssertFalse(bar.canShrink([2]) { $0 == 2 })
        XCTAssertFalse(RightKitShrinkingBar(isAllowed: false, wantsShrunk: true).canShrink([1, 2]) { $0 == 2 })
    }

    @MainActor
    func testAnActionInsideTheIntervalRunsOnceAfterIt() async throws {
        var runs = 0
        let action = RightKitThrottledAction(interval: 0.05) { runs += 1 }
        action.request()
        action.request()
        action.request()
        XCTAssertEqual(runs, 1)
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(runs, 2)
    }

    @MainActor
    func testAHoverIsDroppedOnlyAfterTheGrace() async throws {
        let hover = RightKitHoverGrace(grace: 0.02)
        var target: Int? = 1
        hover.move(from: target, to: nil) { target = $0 }
        hover.move(from: target, to: 1) { target = $0 }
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(target, 1)
        hover.move(from: target, to: nil) { target = $0 }
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertNil(target)
    }
}
