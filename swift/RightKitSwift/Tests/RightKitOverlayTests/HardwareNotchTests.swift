#if os(macOS)
import XCTest
import RightKitOverlay

final class HardwareNotchTests: XCTestCase {
    func testNotchIsWhatTheSideAreasLeave() {
        let side = CGSize(width: 650, height: 32)
        XCTAssertEqual(RightKitHardwareNotch(displayWidth: 1500, left: side, right: side, safeAreaTop: 37),
                       RightKitHardwareNotch(width: 200, height: 37))
        XCTAssertNil(RightKitHardwareNotch(displayWidth: 1300, left: side, right: side, safeAreaTop: 37))
    }

    func testAStripTallerThanTheSafeAreaSetsTheHeight() {
        XCTAssertEqual(RightKitHardwareNotch(displayWidth: 1500, left: CGSize(width: 650, height: 32),
                                             right: CGSize(width: 650, height: 38), safeAreaTop: 30),
                       RightKitHardwareNotch(width: 200, height: 38))
        XCTAssertNil(RightKitHardwareNotch(displayWidth: 1500, left: CGSize(width: 650, height: 0),
                                           right: CGSize(width: 650, height: 0), safeAreaTop: 0))
    }
}
#endif
