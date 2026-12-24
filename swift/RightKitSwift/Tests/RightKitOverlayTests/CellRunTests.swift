import XCTest
@testable import RightKitOverlay

final class CellRunTests: XCTestCase {
    func testLengthAndCentres() {
        XCTAssertEqual(RightKitCellRun.length(count: 3, cell: 10, spacing: 2, padStart: 4, padEnd: 6), 44)
        XCTAssertEqual(RightKitCellRun.length(count: 0, cell: 10, spacing: 2, padStart: 4, padEnd: 6), 10)
        XCTAssertEqual(RightKitCellRun.centre(of: 2, lead: 5, diameter: 8, cell: 10, spacing: 2), 33)
        XCTAssertEqual(RightKitCellRun.fittedSpacing(preferred: 10, count: 3, packed: 30, available: 40), 5)
        XCTAssertEqual(RightKitCellRun.fittedSpacing(preferred: 10, count: 3, packed: 30, available: 20), 0)
        XCTAssertEqual(RightKitCellRun.fittedSpacing(preferred: 10, count: 1, packed: 30, available: 20), 10)
    }

    func testTheNearestCellWithinReach() {
        XCTAssertEqual(RightKitCellRun.nearest(to: 12, centres: [10, 20, 30], reach: 5), 0)
        XCTAssertEqual(RightKitCellRun.nearest(to: 15, centres: [10, 20, 30], reach: 5), 0)
        XCTAssertNil(RightKitCellRun.nearest(to: 36, centres: [10, 20, 30], reach: 5))
        XCTAssertNil(RightKitCellRun.nearest(to: 0, centres: [], reach: 5))
    }

    func testACardStaysInsideTheVisibleRange() {
        XCTAssertEqual(RightKitCellRun.clampedCentre(0, length: 20, within: 0...100), 10)
        XCTAssertEqual(RightKitCellRun.clampedCentre(0, length: 200, within: 0...100), 50)
        XCTAssertEqual(RightKitCellRun.clampedCentre(0, length: 20, within: nil), 0)
    }

    func testTheHoveredCellIsFollowedByIdentity() {
        XCTAssertEqual(RightKitCellRun.followed(1, from: ["a", "b", "c"], to: ["b", "a"]) { $0 }, 0)
        XCTAssertNil(RightKitCellRun.followed(2, from: ["a", "b", "c"], to: ["b", "a"]) { $0 })
        XCTAssertNil(RightKitCellRun.followed(nil, from: ["a"], to: ["a"]) { $0 })
    }

    func testEndZonesReachPastTheBar() {
        func inZone(_ along: CGFloat, trailing: Bool) -> Bool {
            RightKitBarHits.isInEndZone(along: along, across: 10, depth: 40, cell: 100, cellRadius: 10,
                                        length: 120, reach: 16, trailing: trailing)
        }
        XCTAssertTrue(inZone(90, trailing: true))
        XCTAssertTrue(inZone(136, trailing: true))
        XCTAssertFalse(inZone(137, trailing: true))
        XCTAssertTrue(inZone(-16, trailing: false))
        XCTAssertTrue(inZone(110, trailing: false))
        XCTAssertFalse(inZone(111, trailing: false))
    }

    func testAButtonDoesNotTakeTheCellsPartOfIt() {
        let button = RightKitBarHits.buttonPoint(beside: 20, offset: 30, depth: 40, trailing: false)
        XCTAssertEqual(button, CGPoint(x: -10, y: 20))
        XCTAssertTrue(RightKitBarHits.isOnButton(along: -10, across: 20, button: button, radius: 25,
                                                 cell: 20, cellRadius: 12))
        XCTAssertFalse(RightKitBarHits.isOnButton(along: 10, across: 20, button: button, radius: 25,
                                                  cell: 20, cellRadius: 12))
    }

    func testTheLargestCountThatFits() {
        XCTAssertEqual(RightKitBudgetFit.largest(upTo: 12, within: 35) { CGFloat($0) * 10 }, 3)
        XCTAssertEqual(RightKitBudgetFit.largest(upTo: 12, within: 5) { CGFloat($0) * 10 }, 0)
        XCTAssertEqual(RightKitBudgetFit.largest(upTo: 2, within: 100) { CGFloat($0) }, 2)
    }

    func testANewStampDropsWhatWasCached() {
        var cache = RightKitStampedCache<Int, String, Int>()
        XCTAssertNil(cache.value(for: "a", stamp: 1))
        cache.store(7, for: "a")
        XCTAssertEqual(cache.value(for: "a", stamp: 1), 7)
        XCTAssertNil(cache.value(for: "a", stamp: 2))
    }

    func testTheLeadingEndStaysWhereItWas() {
        XCTAssertEqual(RightKitShrinkingBar.leadingEndDrift(full: 100, shown: 60, isOpen: true, hasCutout: false), -20)
        XCTAssertEqual(RightKitShrinkingBar.leadingEndDrift(full: 100, shown: 60, isOpen: false, hasCutout: false), 0)
        XCTAssertEqual(RightKitShrinkingBar.leadingEndDrift(full: 100, shown: 60, isOpen: true, hasCutout: true), 0)
    }
}
