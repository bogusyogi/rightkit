import XCTest
@testable import RightKitUI

final class ScrollFollowTests: XCTestCase {
    func testOnlyTheReaderChangesWhetherTheEndIsNear() {
        let old = BottomDistance(distance: 0, contentHeight: 500)
        let edge = BottomDistance(distance: 80, contentHeight: 500)
        let away = BottomDistance(distance: 81, contentHeight: 500)
        XCTAssertEqual(BottomDistance.isNear(edge, after: old, within: 80), true)
        XCTAssertEqual(BottomDistance.isNear(away, after: old, within: 80), false)
        XCTAssertNil(BottomDistance.isNear(BottomDistance(distance: 300, contentHeight: 800), after: old, within: 80))
    }
}
