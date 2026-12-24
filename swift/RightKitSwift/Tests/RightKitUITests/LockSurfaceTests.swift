import XCTest
@testable import RightKitUI

final class LockSurfaceTests: XCTestCase {
    func testTheLockScreenWinsOverThePrivacyCover() {
        XCTAssertEqual(LockSurface.over(locked: true, covered: true), .lockScreen)
        XCTAssertEqual(LockSurface.over(locked: true, covered: false), .lockScreen)
        XCTAssertEqual(LockSurface.over(locked: false, covered: true), .privacyCover)
        XCTAssertEqual(LockSurface.over(locked: false, covered: false), .content)
    }
}
