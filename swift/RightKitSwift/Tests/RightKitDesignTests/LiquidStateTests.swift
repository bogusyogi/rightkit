import XCTest
@testable import RightKitDesign

final class LiquidStateTests: XCTestCase {
    func testWaitingComesBeforeWorking() {
        XCTAssertEqual(LiquidState(waiting: 2, busy: true), .needsYou(2))
        XCTAssertEqual(LiquidState(waiting: 0, busy: true), .working)
        XCTAssertEqual(LiquidState(waiting: 0, busy: false), .resting)
    }
}
