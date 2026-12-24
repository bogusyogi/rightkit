#if os(macOS)
import XCTest
@testable import RightKitOverlay

private enum Rules: RightKitCutoutGeometry {}

final class BarRulesTests: XCTestCase {
    private let notch = RightKitHardwareNotch(width: 200, height: 32)
    private let track = RightKitBorderTrack(width: 1000, height: 600)

    func testShrinkingTakesTheSettingAndNoCutoutAndAPreviewOverridesTheStoredState() {
        func bar(enabled: Bool = true, hasCutout: Bool = false, stored: Bool = false,
                 preview: Bool? = nil) -> Bool {
            RightKitShrinkingBar(enabled: enabled, hasCutout: hasCutout, stored: stored, preview: preview)
                .isShrunk([1, 2]) { $0 == 2 }
        }
        XCTAssertTrue(bar(stored: true))
        XCTAssertFalse(bar(enabled: false, stored: true))
        XCTAssertFalse(bar(hasCutout: true, stored: true))
        XCTAssertTrue(bar(preview: true))
        XCTAssertFalse(bar(stored: true, preview: false))
    }

    func testOnlyAShrunkBarWithWarningsHasAWarningCell() {
        let shrunk = RightKitShrinkingBar(isAllowed: true, wantsShrunk: true)
        let whole = RightKitShrinkingBar(isAllowed: true, wantsShrunk: false)
        XCTAssertEqual(shrunk.warningCell(of: [1, 2], shown: [2], hasWarnings: true) { $0 == 2 }, 0)
        XCTAssertNil(shrunk.warningCell(of: [1, 2], shown: [2], hasWarnings: false) { $0 == 2 })
        XCTAssertNil(whole.warningCell(of: [1, 2], shown: [1, 2], hasWarnings: true) { $0 == 2 })
        XCTAssertNil(shrunk.warningCell(of: [1, 3], shown: [1, 3], hasWarnings: true) { $0 == 2 })
    }

    func testACutoutCountsOnTheTopEdgeOnly() {
        XCTAssertEqual(notch.counting(on: .top), notch)
        for edge in [RightKitScreenEdge.left, .right, .bottom] {
            XCTAssertNil(notch.counting(on: edge))
            XCTAssertNil(Rules.cutoutProximity(notch, edge: edge, alongOffset: 0))
        }
        XCTAssertNotNil(Rules.cutoutProximity(notch, edge: .top, alongOffset: 0))
    }

    func testAHeldOffBarSavesNoOffset() {
        XCTAssertNil(RightKitCutoutRest.offsetToKeep(5, isHeldOff: true))
        XCTAssertEqual(RightKitCutoutRest.offsetToKeep(5, isHeldOff: false), 5)
    }
    func testOnlyABarNotHeldOffIsRelocatedOnRelease() {
        XCTAssertFalse(RightKitCutoutRest.relocatesOnRelease(isHeldOff: true))
        XCTAssertTrue(RightKitCutoutRest.relocatesOnRelease(isHeldOff: false))
    }

    @MainActor
    private func carry(to position: CGFloat, from edge: RightKitScreenEdge) -> (CGFloat, [String]) {
        var steps: [String] = []
        let offset = Rules.carry(
            to: position, on: track, from: edge,
            dropHover: { steps.append("hover") }, holdOff: { steps.append("held \($0)") },
            turn: { steps.append("turn \($0)") }, notch: { notch },
            bar: { steps.append("bar"); return 100 }, drift: { steps.append("drift"); return 7 })
        return (offset, steps)
    }

    @MainActor
    func testANewEdgeIsAppliedBeforeTheBarIsMeasured() {
        let (offset, steps) = carry(to: 1300, from: .top)
        XCTAssertEqual(steps, ["hover", "held false", "turn right", "drift"])
        XCTAssertEqual(offset, -7)
    }

    @MainActor
    func testBesideTheCutoutTheBarIsHeldOffAndMagnetised() {
        let (offset, steps) = carry(to: 900, from: .right)
        XCTAssertEqual(steps, ["hover", "held false", "turn top", "bar", "held true"])
        let free = RightKitCutoutRest.freeOffset(ofMiddle: 400, cutoutWidth: 200,
                                                 overlap: Rules.cutoutOverlap, bar: 100)
        XCTAssertEqual(offset, Rules.magnetised(free, width: 200, bar: 100))
        let (_, unturned) = carry(to: 900, from: .top)
        XCTAssertEqual(unturned, ["bar", "held true"])
    }

    func testANewOrChangedCardIsNotHeld() {
        var hold = RightKitCardHold()
        hold.isHeld = true
        hold.cardChanged(from: 1, to: 1)
        XCTAssertTrue(hold.isHeld)
        hold.cardChanged(from: 1, to: 2)
        XCTAssertFalse(hold.isHeld)
        hold.isHeld = true
        hold.cardChanged(from: nil, to: 2)
        XCTAssertFalse(hold.isHeld)
    }
}
#endif
