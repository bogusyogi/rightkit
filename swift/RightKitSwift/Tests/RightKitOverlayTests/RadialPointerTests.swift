#if os(macOS)
import XCTest
@testable import RightKitOverlay

final class RadialPointerTests: XCTestCase {
    private let geometry = RightKitRadialGeometry(count: 4, outer: 100, reach: 40, margin: 10,
                                                  centreRadius: 30, bandOffset: 0)

    private func pointer(ringWedge: Int?) -> RightKitRadialPointer {
        RightKitRadialPointer(geometry: geometry, ring: RightKitRadialSlotRing(slotSize: 30, gap: 6, step: 0.3),
                              ringWedge: ringWedge, slotCount: 3)
    }

    func testEnteringTheRingWedgeOpensItAndAnotherWedgeClosesIt() {
        let first = pointer(ringWedge: 0).hover(at: geometry.anchor(0), ringOpen: false)
        XCTAssertTrue(first.ringOpen)
        XCTAssertEqual(first.wedge, 0)
        let second = pointer(ringWedge: 0).hover(at: geometry.anchor(2), ringOpen: true)
        XCTAssertFalse(second.ringOpen)
        XCTAssertEqual(second.wedge, 2)
    }

    func testATapOnAWedgeThatCannotBeChosenAnswersNothing() {
        let wheel = pointer(ringWedge: nil)
        XCTAssertEqual(wheel.tap(at: geometry.anchor(1), ringOpen: false) { _ in true }, .wedge(1))
        XCTAssertEqual(wheel.tap(at: geometry.anchor(1), ringOpen: false) { $0 != 1 }, .nothing)
        XCTAssertEqual(wheel.tap(at: geometry.centre, ringOpen: false) { _ in false }, .centre)
    }

    func testTapOnTheCentreAndOutside() {
        XCTAssertEqual(pointer(ringWedge: nil).tap(at: geometry.centre, ringOpen: false), .centre)
        XCTAssertEqual(pointer(ringWedge: nil).tap(at: .zero, ringOpen: false), .nothing)
    }

    func testItemsAreUniqueAvailableAndCapped() {
        let items = RightKitRadialItems.pick(["a", "b", "a", "gone", "c", "d"], limit: 3) { $0 == "gone" ? nil : $0 }
        XCTAssertEqual(items, ["a", "b", "c"])
    }

    func testTextWrapsAtTheLastSpaceThatFits() {
        XCTAssertEqual(RightKitRadialText.wrappedOnce("one two three", width: 7), ["one two", "three"])
        XCTAssertEqual(RightKitRadialText.wrappedOnce("", width: 7), [])
    }

    func testCentredPlacementStaysInsideTheFrame() {
        let origin = RightKitPointerPlacement.centred(on: CGPoint(x: 0, y: 500), side: 100,
                                                      within: CGRect(x: 0, y: 0, width: 400, height: 400))
        XCTAssertEqual(origin, CGPoint(x: 0, y: 300))
    }
}
#endif
