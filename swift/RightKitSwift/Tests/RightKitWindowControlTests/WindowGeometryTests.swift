import CoreGraphics
import XCTest
@testable import RightKitWindowControl

final class WindowGeometryTests: XCTestCase {
    private let visible = CGRect(x: 0, y: 25, width: 1200, height: 800)
    private let window = CGRect(x: 100, y: 100, width: 400, height: 300)

    private func target(_ action: RightKitWindowAction) -> CGRect? {
        RightKitWindowGeometry.target(for: action, current: window, visible: visible)
    }

    func testHalvesAndThirdsFillTheVisibleFrame() {
        XCTAssertEqual(target(.leftHalf), CGRect(x: 0, y: 25, width: 600, height: 800))
        XCTAssertEqual(target(.bottomRight), CGRect(x: 600, y: 425, width: 600, height: 400))
        XCTAssertEqual(target(.lastThird), CGRect(x: 800, y: 25, width: 400, height: 800))
        XCTAssertEqual(target(.maximize), visible)
    }

    func testDisplayActionsAndRestoreHaveNoGeometryTarget() {
        XCTAssertNil(target(.restore))
        XCTAssertNil(target(.nextDisplay))
        XCTAssertNil(target(.previousDisplay))
    }

    func testNudgeStaysInside() {
        let edge = CGRect(x: 800, y: 25, width: 400, height: 300)
        XCTAssertEqual(RightKitWindowGeometry.target(for: .nudgeRight, current: edge, visible: visible), edge)
    }

    func testMovingToAnotherDisplayKeepsProportions() {
        let destination = CGRect(x: 1200, y: 0, width: 600, height: 400)
        let moved = RightKitWindowGeometry.moved(
            CGRect(x: 600, y: 425, width: 600, height: 400), from: visible, to: destination)
        XCTAssertEqual(moved, CGRect(x: 1500, y: 200, width: 300, height: 200))
    }
}
