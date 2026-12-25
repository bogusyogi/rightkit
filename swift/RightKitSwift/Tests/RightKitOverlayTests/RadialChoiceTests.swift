#if os(macOS)
import XCTest
@testable import RightKitOverlay

final class RadialChoiceTests: XCTestCase {
    func testOnlyAnAvailableHoveredWedgeIsLit() {
        XCTAssertEqual(RightKitRadialPointer.lit(hovered: 1, count: 3, closing: false, isEnabled: { _ in true }), 1)
        XCTAssertNil(RightKitRadialPointer.lit(hovered: 1, count: 3, closing: true, isEnabled: { _ in true }))
        XCTAssertNil(RightKitRadialPointer.lit(hovered: 3, count: 3, closing: false, isEnabled: { _ in true }))
        XCTAssertNil(RightKitRadialPointer.lit(hovered: 1, count: 3, closing: false, isEnabled: { _ in false }))
    }

    func testTheHoveredSlotIsDescribedBeforeTheLitWedge() {
        XCTAssertEqual(RightKitRadialPointer.described(ringOpen: true, slot: 0, slotCount: 1, lit: 2), .slot(0))
        XCTAssertEqual(RightKitRadialPointer.described(ringOpen: false, slot: 0, slotCount: 1, lit: 2), .wedge(2))
        XCTAssertEqual(RightKitRadialPointer.described(ringOpen: true, slot: 1, slotCount: 1, lit: nil), .nothing)
    }

    func testAnEventPointIsFlippedToTheScreen() {
        XCTAssertEqual(RightKitPointerPlacement.screenPoint(eventPoint: CGPoint(x: 3, y: 10), primaryHeight: 100),
                       CGPoint(x: 3, y: 90))
    }

    @MainActor
    func testAnUnavailableToolDoesNotRunOrStamp() {
        let log = RightKitToolRunLog()
        var runs = 0
        XCTAssertFalse(log.run(enabled: false) { runs += 1 })
        XCTAssertNil(log.lastRun)
        XCTAssertTrue(log.run(enabled: true, { runs += 1 }, now: { Date(timeIntervalSince1970: 1) }))
        XCTAssertEqual(log.lastRun, Date(timeIntervalSince1970: 1))
        XCTAssertEqual(runs, 1)
    }
}
#endif
