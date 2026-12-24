#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitScreenLockTests: XCTestCase {
    /// The session helper it used is gone from macOS. The call is only looked up: making it would
    /// lock the machine, so this does not show that the screen locks or what a failure returns.
    func testThisMacOffersTheLockCall() {
        XCTAssertNotNil(RightKitScreenLock.lockCall())
    }
}
#endif
