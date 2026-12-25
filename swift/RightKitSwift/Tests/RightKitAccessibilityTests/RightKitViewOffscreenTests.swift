#if os(macOS)
import AppKit
import XCTest
@testable import RightKitAccessibility

@MainActor
final class RightKitViewOffscreenTests: XCTestCase {
    private func makeWindow() -> NSWindow {
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 40, height: 40), styleMask: .borderless,
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return window
    }

    func testAFrameThatReachesADisplayIsNotOrderedFront() throws {
        let screen = try XCTUnwrap(NSScreen.screens.first).frame
        let window = makeWindow()
        defer { window.close() }
        let placement = RightKitViewReadServer.orderOffscreen(
            window, at: CGRect(x: screen.midX, y: screen.midY, width: 40, height: 40))
        XCTAssertEqual(placement, .onScreenBefore)
        XCTAssertFalse(window.isVisible)
    }

    func testAChangeOfDisplaysEndsTheService() {
        let window = makeWindow()
        defer { window.close() }
        let frame = RightKitViewReadServer.offscreen(window.frame)
        XCTAssertEqual(RightKitViewReadServer.orderOffscreen(window, at: frame), .placed)
        var refusals: [RightKitViewReadServer.Refusal] = []
        var ends = 0
        let server = RightKitViewReadServer(
            window: window, idPrefix: "test.",
            readable: RightKitReadableValue(idPrefix: "test.", idSuffix: ".value", maxBytes: 16, pattern: ".*"),
            isNode: { _ in false }, refused: { refusals.append($0) }, ended: { ends += 1 })
        XCTAssertTrue(server.start())
        NotificationCenter.default.post(name: NSApplication.didChangeScreenParametersNotification, object: nil)
        server.stop()
        XCTAssertEqual(refusals, [.displayChanged])
        XCTAssertEqual(ends, 1)
    }
}
#endif
