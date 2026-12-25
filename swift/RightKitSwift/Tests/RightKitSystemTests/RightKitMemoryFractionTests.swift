#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitMemoryFractionTests: XCTestCase {
    func testAFractionStaysWithinZeroAndOne() {
        XCTAssertEqual(RightKitHostStats.unitFraction(-0.2), 0)
        XCTAssertEqual(RightKitHostStats.unitFraction(0.4), 0.4)
        XCTAssertEqual(RightKitHostStats.unitFraction(1.3), 1)
    }
}
#endif
