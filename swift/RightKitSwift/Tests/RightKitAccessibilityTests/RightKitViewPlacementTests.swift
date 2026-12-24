#if os(macOS)
import XCTest
@testable import RightKitAccessibility

final class RightKitViewPlacementTests: XCTestCase {
    func testAFrameIsDrawableOnlyWhereADisplayShowsIt() {
        let screen = CGRect(x: 0, y: 0, width: 100, height: 100)
        XCTAssertTrue(RightKitViewReadServer.isDrawable(CGRect(x: 90, y: 0, width: 40, height: 10), on: screen))
        XCTAssertFalse(RightKitViewReadServer.isDrawable(CGRect(x: 200, y: 0, width: 40, height: 10), on: screen))
        XCTAssertFalse(RightKitViewReadServer.isDrawable(
            CGRect(x: 0, y: 0, width: CGFloat.infinity, height: 10), on: screen))
    }
}
#endif
