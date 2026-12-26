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
        XCTAssertEqual(RightKitSpotlightOverlay.cardFrame(size: size, hole: low, screens: [(all, all)])?.origin,
                       CGPoint(x: 0, y: 70))
        let high = CGRect(x: 600, y: 600, width: 300, height: 50)
        XCTAssertEqual(RightKitSpotlightOverlay.cardFrame(size: size, hole: high, screens: [(all, all)])?.origin,
                       CGPoint(x: 580, y: 466))
    }

    /// A laptop and a taller screen beside it, tops aligned: under the laptop there is no screen,
    /// though the union of the two reaches there.
    func testCardStaysOnTheScreenThatHoldsTheHole() {
        let size = NSSize(width: 320, height: 124)
        let laptop = (frame: CGRect(x: 0, y: 0, width: 1440, height: 900),
                      visible: CGRect(x: 0, y: 0, width: 1440, height: 875))
        let external = (frame: CGRect(x: 1440, y: -540, width: 2560, height: 1440),
                        visible: CGRect(x: 1440, y: -540, width: 2560, height: 1415))
        func card(_ hole: CGRect) -> CGRect? {
            RightKitSpotlightOverlay.cardFrame(size: size, hole: hole, screens: [laptop, external])
        }
        // A maximised window on the laptop.
        XCTAssertEqual(card(laptop.visible)?.origin, CGPoint(x: 1120, y: 751))
        // Across both, mostly on the external screen.
        XCTAssertEqual(card(CGRect(x: 1340, y: 100, width: 500, height: 200))?.origin,
                       CGPoint(x: 1520, y: -34))
        // In the gap under the laptop.
        XCTAssertNil(card(CGRect(x: 100, y: -300, width: 200, height: 100)))
    }

    func testOnlyAWholeCardOnAScreenLetsTheDimTakeClicks() {
        let screen = CGRect(x: 0, y: 0, width: 1000, height: 800)
        XCTAssertTrue(RightKitSpotlightOverlay.blocks(
            card: CGRect(x: 680, y: 676, width: 320, height: 124), visible: [screen]))
        XCTAssertFalse(RightKitSpotlightOverlay.blocks(
            card: CGRect(x: 0, y: -134, width: 320, height: 124), visible: [screen]))
        XCTAssertFalse(RightKitSpotlightOverlay.blocks(card: .zero, visible: [screen]))
    }
}
#endif
