#if os(macOS)
import CoreGraphics
import XCTest
@testable import RightKitOverlay

final class SpotlightGeometryTests: XCTestCase {
    private let all = CGRect(x: 0, y: 0, width: 1000, height: 800)

    func testBandsCoverEverythingButTheHole() {
        let hole = CGRect(x: 100, y: 200, width: 300, height: 100)
        let bands = RightKitSpotlightOverlay.bands(around: hole, in: all)
        let covered = bands.reduce(CGFloat(0)) { $0 + $1.width * $1.height }
        XCTAssertEqual(covered, all.width * all.height - hole.width * hole.height)
        XCTAssertFalse(bands.contains { !$0.intersection(hole).isEmpty })
    }

    func testCardMovesAboveWhenThereIsNoRoomBelow() {
        let size = NSSize(width: 320, height: 124)
        let low = CGRect(x: 0, y: 10, width: 100, height: 50)
        XCTAssertEqual(RightKitSpotlightOverlay.cardFrame(size: size, hole: low, all: all).origin,
                       CGPoint(x: 0, y: 70))
        let high = CGRect(x: 600, y: 600, width: 300, height: 50)
        XCTAssertEqual(RightKitSpotlightOverlay.cardFrame(size: size, hole: high, all: all).origin,
                       CGPoint(x: 580, y: 466))
    }
}
#endif
