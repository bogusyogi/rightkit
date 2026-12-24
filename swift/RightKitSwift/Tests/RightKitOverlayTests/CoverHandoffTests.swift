#if os(macOS)
import XCTest
import AppKit
import SwiftUI
import RightKitOverlay

@MainActor
private final class Handed {
    var empties = 0
    let panel = NSWindow(contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: true)
    private(set) lazy var handoff: RightKitCoverHandoff<Text> = .init(level: .statusBar) { [unowned self] _ in
        self.empties += 1
        return Text(verbatim: "")
    }

    func draw(on screen: NSScreen) {
        handoff.draw(Text(verbatim: "carried"), on: screen) { [panel] in panel }
    }
}

@MainActor
final class CoverHandoffTests: XCTestCase {
    private func display() throws -> NSScreen {
        guard let screen = NSScreen.screens.first else { throw XCTSkip("no display") }
        return screen
    }

    /// Lets what is already queued on the main queue run.
    private func turn() async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { done.resume() }
        }
    }

    func testThePanelGoesATurnAfterTheCoverHasDrawn() async throws {
        let screen = try display()
        let handed = Handed()
        handed.handoff.prepare(on: screen)
        XCTAssertEqual(handed.empties, 1)
        XCTAssertFalse(handed.handoff.isCovering)
        handed.draw(on: screen)
        XCTAssertTrue(handed.handoff.isCovering)
        XCTAssertEqual(handed.panel.alphaValue, 1)
        await turn()
        XCTAssertEqual(handed.panel.alphaValue, 0)
        handed.handoff.end()
    }

    func testThePanelIsPlacedAndShownBeforeTheCoverEmpties() async throws {
        let screen = try display()
        let handed = Handed()
        handed.draw(on: screen)
        await turn()
        var placedAt: [CGFloat] = []
        handed.handoff.giveBack(to: handed.panel) { placedAt.append(handed.panel.alphaValue) }
        XCTAssertEqual(placedAt, [0])
        XCTAssertEqual(handed.panel.alphaValue, 1)
        XCTAssertFalse(handed.handoff.isCovering)
        XCTAssertEqual(handed.empties, 0)
        await turn()
        XCTAssertEqual(handed.empties, 1)
        handed.handoff.end()
    }

    func testAGiveBackBeforeThePanelWentLeavesItUp() async throws {
        let screen = try display()
        let handed = Handed()
        handed.draw(on: screen)
        handed.handoff.giveBack(to: handed.panel) {}
        await turn()
        XCTAssertEqual(handed.panel.alphaValue, 1)
        handed.handoff.end()
    }

    func testADrawBeforeTheCoverEmptiesKeepsTheDrawing() async throws {
        let screen = try display()
        let handed = Handed()
        handed.draw(on: screen)
        await turn()
        handed.handoff.giveBack(to: handed.panel) {}
        handed.draw(on: screen)
        await turn()
        XCTAssertEqual(handed.empties, 0)
        XCTAssertEqual(handed.panel.alphaValue, 0)
        handed.handoff.end()
    }

    func testACoverThatHasEndedIsNotEmptied() async throws {
        let screen = try display()
        let handed = Handed()
        handed.draw(on: screen)
        await turn()
        handed.handoff.giveBack(to: handed.panel) {}
        handed.handoff.end()
        await turn()
        XCTAssertEqual(handed.empties, 0)
    }

    func testGivingBackWithNothingCoveredDoesNothing() {
        let handed = Handed()
        handed.panel.alphaValue = 0.5
        var placed = 0
        handed.handoff.giveBack(to: handed.panel) { placed += 1 }
        XCTAssertEqual(placed, 0)
        XCTAssertEqual(handed.panel.alphaValue, 0.5, accuracy: 0.01)
    }
}
#endif
