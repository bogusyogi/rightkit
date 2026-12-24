#if os(macOS)
import XCTest
import RightKitOverlay

final class CameraHousingTests: XCTestCase {
    func testHousingIsWhatTheSideAreasLeave() {
        let side = CGSize(width: 650, height: 32)
        XCTAssertEqual(RightKitCameraHousing(displayWidth: 1500, left: side, right: side, safeAreaTop: 37),
                       RightKitCameraHousing(width: 200, height: 37))
        XCTAssertNil(RightKitCameraHousing(displayWidth: 1300, left: side, right: side, safeAreaTop: 37))
    }
}
#endif
