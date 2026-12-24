#if os(macOS)
import XCTest
import AppKit
import RightKitOverlay

final class BorderTrackTests: XCTestCase {
    private let track = RightKitBorderTrack(width: 1000, height: 600)
    private let frame = CGRect(x: 0, y: 0, width: 1000, height: 600)

    func testPlaceAndPositionAgreeOnEveryEdge() {
        for (position, edge, along) in [(100, RightKitScreenEdge.top, 100), (1100, .right, 100),
                                        (1700, .bottom, 900), (3100, .left, 100)] as [(CGFloat, RightKitScreenEdge, CGFloat)] {
            let place = track.place(at: position)
            XCTAssertEqual(place.edge, edge)
            XCTAssertEqual(place.along, along)
            XCTAssertEqual(track.position(on: edge, along: along), position)
        }
        XCTAssertEqual(track.wrapped(-100), track.perimeter - 100)
        XCTAssertEqual(track.shortest(track.perimeter - 10), -10)
        XCTAssertEqual(track.offsetFromMiddle(1100), -200)
    }

    func testBendRoundACornerAndLandingPastIt() throws {
        let bend = try XCTUnwrap(track.corner(for: 990, length: 100))
        XCTAssertEqual(bend.corner, .topRight)
        XCTAssertEqual(bend.before, 60)
        XCTAssertEqual(bend.after, 40)
        XCTAssertEqual(track.landing(across: bend) { _ in 100 }, 949)
        XCTAssertNil(track.corner(for: 500, length: 100))
        XCTAssertNil(track.bend(at: 500) { _ in 100 }.bend)
        XCTAssertEqual(track.bend(at: 500, stretch: 0.5) { _ in 100 }.length, 150)
    }

    func testRestingStaysWithinTheEdge() {
        XCTAssertEqual(track.resting(10, length: { _ in 100 }, trailingRoom: 20), 50)
        XCTAssertEqual(track.resting(990, length: { _ in 100 }, trailingRoom: 20), 930)
        XCTAssertEqual(track.resting(10, length: { _ in 1200 }, trailingRoom: 0), 500)
    }

    func testPointerKeepsItsEdgeUntilAnotherIsClearlyNearer() {
        let pointer = RightKitBorderPointer(cornerReach: 160, switchMargin: 40)
        XCTAssertEqual(pointer.stickyEdge(current: .top, pointer: CGPoint(x: 280, y: 300), frame: frame), .top)
        XCTAssertEqual(pointer.stickyEdge(current: .top, pointer: CGPoint(x: 250, y: 300), frame: frame), .left)
        XCTAssertEqual(pointer.reading(of: CGPoint(x: 20, y: 20), on: track, nearest: .top), .corner(.topLeft))
        XCTAssertEqual(pointer.reading(of: CGPoint(x: 500, y: 20), on: track, nearest: .top), .edge(.top))
    }

    func testGripHoldsThroughAChangeOfReading() {
        var pointer = RightKitBorderPointer(cornerReach: 160, switchMargin: 40)
        pointer.grab(at: CGPoint(x: 500, y: 600), on: frame, edge: .top, middle: 530)
        XCTAssertEqual(pointer.grip, 30)
        let before = pointer.follow(CGPoint(x: 839, y: 599), on: frame)
        let after = pointer.follow(CGPoint(x: 841, y: 599), on: frame)
        XCTAssertLessThan(abs(track.shortest(after - before)), 5)
    }

    func testSpringClosesTheGap() {
        let spring = RightKitBorderSpring(response: 0.2, damping: 0.84)
        var gap: CGFloat = 100, velocity: CGFloat = 0
        for _ in 0..<120 {
            let step = spring.step(gap: gap, velocity: velocity, elapsed: 1.0 / 60)
            gap -= step.moved
            velocity = step.velocity
        }
        XCTAssertLessThan(abs(gap), 0.3)
    }

    func testCutoutPickUpAndPutDown() {
        XCTAssertNil(RightKitCutoutRest.pickUp(isHeldOff: true, isJoined: true) { 1 })
        XCTAssertEqual(RightKitCutoutRest.pickUp(isHeldOff: false, isJoined: true) { 5 }?.offset, 5)
        XCTAssertEqual(RightKitCutoutRest.putDown(isHeldOff: false, offset: 3, landing: { _ in 0 }, standing: { $0 }),
                       .asItIs)
        XCTAssertEqual(RightKitCutoutRest.putDown(isHeldOff: true, offset: 3, landing: { _ in 0 }, standing: { $0 }),
                       .joins(0))
        XCTAssertEqual(RightKitCutoutRest.putDown(isHeldOff: true, offset: 3, landing: { _ in nil }, standing: { $0 + 1 }),
                       .stands(4))
        XCTAssertEqual(RightKitCutoutRest.freeOffset(ofMiddle: 200, cutoutWidth: 180, overlap: 12, bar: 100), 72)
    }

    func testOnlyTheTopEdgeStandsBesideACutout() {
        func beside(_ position: CGFloat) -> Bool {
            track.isBesideCutout(position, cutoutWidth: 180, overlap: 12, bar: 100) { $0 == 72 }
        }
        XCTAssertTrue(beside(700))
        XCTAssertFalse(beside(1100))
    }

    func testAlongDisplayMeasuresFromTheDisplayStart() {
        let panel = NSRect(x: 100, y: 200, width: 300, height: 50)
        XCTAssertEqual(RightKitScreenEdge.top.alongDisplay(10, of: panel, on: frame), 110)
        XCTAssertEqual(RightKitScreenEdge.left.alongDisplay(10, of: panel, on: frame), 360)
    }
}
#endif
