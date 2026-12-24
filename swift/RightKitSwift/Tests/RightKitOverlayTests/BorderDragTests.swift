#if os(macOS)
import XCTest
import AppKit
@testable import RightKitOverlay

/// Logs each call as its name, then the drag's `isDragging` and `isSettling` at that moment.
@MainActor
private final class Carried: RightKitBorderDragHost {
    var borderScreen: NSScreen?
    var borderEdge: RightKitScreenEdge = .top
    var borderGrab: (panel: NSRect, middle: CGFloat)?
    var borderTrailingRoom: CGFloat = 0
    var keeps = false
    var bend: RightKitBorderTrack.Bend?
    var log: [String] = []
    var placed: [CGFloat] = []
    let drag = RightKitBorderDrag(follow: .init(response: 0.2, damping: 0.84),
                                  settle: .init(response: 0.3, damping: 0.74),
                                  cornerReach: 160, switchMargin: 40, rests: 0.01)

    init() { drag.host = self }

    var names: [String] { log.map { String($0.prefix { $0 != " " }) } }

    private func note(_ name: String) { log.append("\(name) \(drag.isDragging) \(drag.isSettling)") }

    func borderLength(on edge: RightKitScreenEdge) -> CGFloat { 200 }
    func borderKeeps(_ position: CGFloat, on track: RightKitBorderTrack) -> Bool { keeps }
    func borderDragBegan() { note("began") }
    func borderDragPrepare(on screen: NSScreen) { note("prepare") }
    func borderDragReleased() { note("released") }
    func borderDraw(at position: CGFloat, velocity: CGFloat, on screen: NSScreen) -> RightKitBorderTrack.Bend? {
        note("draw")
        placed.append(position)
        return bend
    }
    func borderPut(at position: CGFloat, on screen: NSScreen) { note("put"); placed.append(position) }
    func borderUncover(at position: CGFloat, on screen: NSScreen) { note("uncover"); placed.append(position) }
    func borderDragLanding() { note("landing") }
    func borderDragMovedEdge() { note("movedEdge") }
    func borderDragEnded() { note("ended") }
    func borderDragRested() { note("rested") }
}

@MainActor
final class BorderDragTests: XCTestCase {
    private func display() throws -> NSScreen {
        guard let screen = NSScreen.screens.first else { throw XCTSkip("no display") }
        return screen
    }

    private func waitForRest(_ host: Carried) async throws {
        var waits = 0
        while !host.names.contains("rested"), waits < 100 {
            try await Task.sleep(nanoseconds: 10_000_000)
            waits += 1
        }
    }

    private func settle(_ drag: RightKitBorderDrag) {
        var frame = 1
        while drag.isSettling, frame < 1000 {
            drag.step(at: Double(frame) / 60, duration: 1.0 / 60)
            frame += 1
        }
    }

    func testReleaseThenFinishThenRest() async throws {
        let host = Carried()
        host.drag.begin()
        host.drag.end()
        XCTAssertEqual(host.log, ["began true false", "released true false",
                                  "landing true false", "ended false false"])
        try await waitForRest(host)
        XCTAssertEqual(host.log.last, "rested false false")
        XCTAssertEqual(host.log.count, 5)
    }

    func testAMoveToAnotherEdgeIsToldBeforeTheEnd() {
        let host = Carried()
        host.drag.begin()
        host.borderEdge = .left
        host.drag.end()
        XCTAssertEqual(host.names, ["began", "released", "landing", "movedEdge", "ended"])
    }

    func testAnotherDragBeforeTheRestCancelsIt() async throws {
        let host = Carried()
        host.drag.begin()
        host.drag.end()
        host.drag.begin()
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertFalse(host.names.contains("rested"))
        host.drag.end()
        try await waitForRest(host)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(host.names.filter { $0 == "rested" }.count, 1)
    }

    func testAReleaseWithoutADragDoesNothing() {
        let host = Carried()
        host.drag.end()
        XCTAssertEqual(host.log, [])
    }

    func testAReleaseSettlesBeforeItFinishes() async throws {
        let host = Carried()
        host.borderScreen = try display()
        host.drag.begin()
        host.drag.end()
        XCTAssertTrue(host.drag.isDragging)
        XCTAssertTrue(host.drag.isSettling)
        host.drag.begin()
        host.drag.end()
        XCTAssertEqual(host.names, ["began", "prepare", "released"])
        host.drag.step(at: 0, duration: 1.0 / 60)
        settle(host.drag)
        XCTAssertEqual(host.log, ["began true false", "prepare true false", "released true false",
                                  "draw true true", "landing true false", "draw true false",
                                  "uncover false false", "ended false false"])
        XCTAssertEqual(Set(host.placed).count, 1)
        try await waitForRest(host)
        XCTAssertEqual(host.log.last, "rested false false")
    }

    func testAReleaseLeavesAKeptPlaceAsItIs() throws {
        let host = Carried()
        host.borderScreen = try display()
        host.keeps = true
        host.drag.begin()
        host.drag.step(at: 0, duration: 1.0 / 60)
        host.drag.end()
        settle(host.drag)
        XCTAssertEqual(host.names, ["began", "prepare", "uncover", "put", "released", "landing",
                                    "uncover", "put", "uncover", "ended"])
        XCTAssertEqual(Set(host.placed).count, 1)
    }

    func testAReleaseAcrossACornerLandsClearAndRestsWithinTheEdge() throws {
        let host = Carried()
        let screen = try display()
        host.borderScreen = screen
        host.borderTrailingRoom = 30
        host.bend = .init(corner: .topRight, before: 140, after: 60)
        host.drag.begin()
        host.drag.step(at: 0, duration: 1.0 / 60)
        host.drag.end()
        settle(host.drag)
        XCTAssertFalse(host.drag.isDragging)
        XCTAssertEqual(try XCTUnwrap(host.placed.last), screen.frame.width - 130, accuracy: 0.001)
    }
}
#endif
