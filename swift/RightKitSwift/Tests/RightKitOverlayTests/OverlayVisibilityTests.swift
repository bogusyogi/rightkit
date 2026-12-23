#if os(macOS)
import XCTest
import AppKit
import RightKitOverlay

final class OverlayVisibilityTests: XCTestCase {
    @MainActor
    func testWindowThatWasOrderedOutIsOffScreenNotUnknown() throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 64, height: 64),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.orderFrontRegardless()
        window.orderOut(nil)
        defer { window.close() }
        let id = try XCTUnwrap(window.windowNumber > 0 ? CGWindowID(window.windowNumber) : nil)
        // WindowServer drops the entry asynchronously; wait up to 2 s.
        let deadline = Date(timeIntervalSinceNow: 2)
        while RightKitWindowVisibility.isOnScreen(id) != false, Date() < deadline {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        }
        XCTAssertEqual(RightKitWindowVisibility.isOnScreen(id), false)
    }

    @MainActor
    func testExclusionSetsTheSharingType() {
        var configuration = RightKitOverlayPanelConfiguration.standard(kind: .pill)
        configuration.excludesFromCapture = true
        let panel = RightKitOverlayPanel(contentRect: NSRect(x: -20000, y: -20000, width: 64, height: 10),
                                         kind: .pill, configuration: configuration)
        XCTAssertEqual(panel.sharingType, NSWindow.SharingType.none)
    }
}
#endif
