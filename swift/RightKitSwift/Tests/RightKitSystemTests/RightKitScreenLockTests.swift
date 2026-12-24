#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitScreenLockTests: XCTestCase {
    /// The session helper it used is gone from macOS. The call is only looked up, never made.
    func testThisMacOffersTheLockCall() {
        XCTAssertNotNil(RightKitScreenLock.lockCall())
    }
}
#endif
