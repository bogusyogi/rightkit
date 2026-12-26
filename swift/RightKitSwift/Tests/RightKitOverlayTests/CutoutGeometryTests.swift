#if os(macOS)
import XCTest
@testable import RightKitOverlay

private enum Rules: RightKitCutoutGeometry {}

private struct Panel: RightKitEdgePlacing {
    var screenEdge: RightKitScreenEdge
    var panelSize: CGSize
}

final class CutoutGeometryTests: XCTestCase {
    private let notch = RightKitHardwareNotch(width: 200, height: 32)
    private let screen = CGRect(x: 0, y: 0, width: 1000, height: 800)

    func testTheBarSwapsEndsPastTheFlip() {
        XCTAssertFalse(Rules.cutoutStanding(alongOffset: 0).atTrailingEnd)
        XCTAssertEqual(Rules.cutoutStanding(alongOffset: 0).overlap, 12)
        XCTAssertTrue(Rules.cutoutStanding(alongOffset: -30).atTrailingEnd)
        XCTAssertEqual(Rules.cutoutStanding(alongOffset: -30).overlap, 30)
    }

    func testFreeAndStandingOffsetsRoundTrip() {
        let free = Rules.freeOffset(fromStanding: -30, width: 200, bar: 100)
        XCTAssertEqual(free, -258)
        XCTAssertEqual(Rules.standingOffset(fromFree: free, width: 200, bar: 100), -30)
    }

    func testAReleaseNearTheCutoutLands() {
        XCTAssertEqual(Rules.cutoutLanding(alongOffset: 10, width: 200, bar: 100), 0)
        XCTAssertNil(Rules.cutoutLanding(alongOffset: 500, width: 200, bar: 100))
        XCTAssertEqual(Rules.magnetised(24, width: 200, bar: 100), 18.9, accuracy: 0.001)
        XCTAssertEqual(Rules.magnetised(100, width: 200, bar: 100), 100)
    }

    func testProximityJoinsOnlyWithinTheTravel() {
        XCTAssertNil(Rules.cutoutProximity(nil, edge: .top, alongOffset: 0))
        XCTAssertEqual(Rules.cutoutProximity(notch, edge: .top, alongOffset: 0)?.joined, true)
        XCTAssertEqual(Rules.cutoutProximity(notch, edge: .top, alongOffset: 20)?.joined, false)
        XCTAssertNil(Rules.cutoutProximity(notch, edge: .top, alongOffset: 40))
        XCTAssertEqual(Rules.cutoutProximity(notch, edge: .top, alongOffset: 0, heldBar: 100)?.joined, false)
    }

    func testOnlyASettledJoinChangeAnimates() {
        let joined = Rules.cutoutProximity(notch, edge: .top, alongOffset: 0)
        let near = Rules.cutoutProximity(notch, edge: .top, alongOffset: 20)
        XCTAssertTrue(RightKitCutoutProximity.animatesChange(from: joined, to: near, settled: true))
        XCTAssertFalse(RightKitCutoutProximity.animatesChange(from: joined, to: near, settled: false))
        XCTAssertFalse(RightKitCutoutProximity.animatesChange(from: nil, to: joined, settled: true))
    }

    func testOnlyAJoinedBarOfOneCellWithReadingsReadsAcrossTheCutout() {
        let joined = Rules.cutoutProximity(notch, edge: .top, alongOffset: 0)
        let near = Rules.cutoutProximity(notch, edge: .top, alongOffset: 20)
        XCTAssertTrue(RightKitCutoutProximity.readsAcross(joined, showsReadings: true, cellCount: 1))
        XCTAssertFalse(RightKitCutoutProximity.readsAcross(joined, showsReadings: false, cellCount: 1))
        XCTAssertFalse(RightKitCutoutProximity.readsAcross(joined, showsReadings: true, cellCount: 0))
        XCTAssertFalse(RightKitCutoutProximity.readsAcross(joined, showsReadings: true, cellCount: 2))
        XCTAssertFalse(RightKitCutoutProximity.readsAcross(near, showsReadings: true, cellCount: 1))
        XCTAssertFalse(RightKitCutoutProximity.readsAcross(nil, showsReadings: true, cellCount: 1))
    }

    func testTheBarsDepthFollowsTheCutoutThenWhetherItIsOpen() {
        func depth(_ cutout: RightKitCutoutProximity?, isExpanded: Bool) -> CGFloat {
            RightKitCutoutProximity.barDepth(cutout, isExpanded: isExpanded, resting: 8, expanded: 60, merged: 44)
        }
        let joined = Rules.cutoutProximity(notch, edge: .top, alongOffset: 0)
        let near = Rules.cutoutProximity(notch, edge: .top, alongOffset: 20)
        XCTAssertEqual(depth(joined, isExpanded: false), 44)
        XCTAssertEqual(depth(joined, isExpanded: true), 44)
        XCTAssertEqual(depth(near, isExpanded: false), 8)
        XCTAssertEqual(depth(near, isExpanded: true), 60)
        XCTAssertEqual(depth(nil, isExpanded: false), 8)
        XCTAssertEqual(depth(nil, isExpanded: true), 60)
    }

    func testThePanelIsPlacedOnItsEdgeAndSteeredAroundTheCutout() {
        XCTAssertEqual(Rules.panelFrame(on: screen, hardwareNotch: nil,
                                        panelSize: CGSize(width: 100, height: 300), edge: .right),
                       CGRect(x: 900, y: 250, width: 100, height: 300))
        XCTAssertEqual(Rules.panelFrame(on: screen, hardwareNotch: notch,
                                        panelSize: CGSize(width: 600, height: 100), edge: .top),
                       CGRect(x: 200, y: 700, width: 600, height: 100))
        XCTAssertEqual(Rules.panelFrame(on: screen, hardwareNotch: notch,
                                        panelSize: CGSize(width: 200, height: 100), edge: .top,
                                        alongOffset: 100, slack: 10).origin.x, 678)
    }

    func testWingsStandOnEitherSideOfTheCutout() {
        let cutout = RightKitCutoutProximity(depth: 32, overlap: 12, width: 200)
        XCTAssertEqual(Rules.cutoutSpan(cutout, bar: 100), 520)
        let wings = Rules.cutoutWings(cutout, span: 520, slack: 10, drawn: 100, depth: 40, bar: 100,
                                      holdsOff: false, revealsOther: false, otherLimit: nil, otherDepth: 34)
        XCTAssertEqual(wings.map(\.lead), [82, 358])
        XCTAssertEqual(wings.map(\.carriesCells), [false, true])
        XCTAssertEqual(wings.map(\.length), [100, 100])
    }

    func testTheCutoutsWallsAgainstABar() {
        let relation = RightKitCutoutSpanRelation(holeMiddle: 270, holeWidth: 200, barLead: 358, barLength: 100)
        XCTAssertEqual(relation.from, -188)
        XCTAssertEqual(relation.to, 12)
        XCTAssertTrue(relation.overlaps)
        XCTAssertFalse(relation.easesBefore)
        XCTAssertTrue(relation.easesAfter)
        XCTAssertTrue(relation.nearEndInside)
        XCTAssertFalse(relation.farEndInside)
    }

    func testANeckStretchesOnlyAcrossAShortGap() {
        let cutout = RightKitCutoutProximity(depth: 32, overlap: 2, width: 200, joined: false)
        func bar(at lead: CGFloat) -> RightKitCutoutWing {
            RightKitCutoutWing(id: 0, lead: lead, onTheLeft: false, carriesCells: true, length: 100, depth: 40)
        }
        let neck = Rules.cutoutNeck(cutout, holeMiddle: 270, bar: bar(at: 380), holdsOff: true, isOpen: true)
        XCTAssertEqual(neck?.wall, 370)
        XCTAssertEqual(neck?.side, 1)
        XCTAssertEqual(neck?.apart ?? 0, 10.0 / 48, accuracy: 0.0001)
        XCTAssertNil(Rules.cutoutNeck(cutout, holeMiddle: 270, bar: bar(at: 430), holdsOff: true, isOpen: true))
        XCTAssertNil(Rules.cutoutNeck(cutout, holeMiddle: 270, bar: bar(at: 380), holdsOff: true, isOpen: false))
    }

    func testPanelCoordinatesFollowTheEdge() {
        let panel = Panel(screenEdge: .right, panelSize: CGSize(width: 100, height: 400))
        XCTAssertEqual(panel.point(along: 10, across: 20), CGPoint(x: 80, y: 10))
        XCTAssertEqual(panel.across(of: CGPoint(x: 80, y: 10)), 20)
        XCTAssertEqual(panel.rect(along: 10, across: 20, length: 30, depth: 5),
                       CGRect(x: 75, y: 10, width: 5, height: 30))
        XCTAssertEqual(RightKitScreenEdge.top.size(length: 30, depth: 5), CGSize(width: 30, height: 5))
    }

    func testThePinnedScreenComesBeforeTheActiveOne() {
        let screens = ["a", "b", "c"]
        XCTAssertEqual(RightKitDisplayLookup.preferred(screens, pinned: "b", id: { $0 }, active: "c"), "b")
        XCTAssertEqual(RightKitDisplayLookup.preferred(screens, pinned: "z", id: { $0 }, active: "c"), "c")
        XCTAssertEqual(RightKitDisplayLookup.preferred(screens, pinned: nil, id: { _ in nil }, active: nil), "a")
    }
}
#endif
