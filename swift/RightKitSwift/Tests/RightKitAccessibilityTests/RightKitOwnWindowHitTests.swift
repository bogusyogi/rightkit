#if os(macOS)
import AppKit
import XCTest
@testable import RightKitAccessibility

/// AppKit answers a hit test on this process's own window on the calling thread, so a lookup from a
/// background queue ran a view's main-actor `hitTest` there and ended the app.
@MainActor
final class RightKitOwnWindowHitTests: XCTestCase {
    private final class HitView: NSView {
        nonisolated(unsafe) static var hits = 0
        override func hitTest(_ point: NSPoint) -> NSView? {
            Self.hits += 1
            return super.hitTest(point)
        }
    }

    func testABackgroundLookupOverTheAppsOwnWindowIsSafe() async throws {
        try XCTSkipUnless(AXIsProcessTrusted(), "Accessibility is not granted to the test host")
        guard let screen = NSScreen.screens.first else { throw XCTSkip("no display") }
        NSApplication.shared.setActivationPolicy(.accessory)
        NSApplication.shared.finishLaunching()
        let frame = CGRect(x: screen.frame.midX, y: screen.frame.midY, width: 40, height: 40)
        let window = NSPanel(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.isOpaque = false
        // A fully clear window is never hit; this tint cannot be seen.
        window.backgroundColor = NSColor(white: 0.5, alpha: 0.02)
        window.hasShadow = false
        window.contentView = HitView(frame: CGRect(origin: .zero, size: frame.size))
        window.orderFrontRegardless()
        defer { window.close() }

        let point = CGPoint(x: frame.midX, y: screen.frame.maxY - frame.midY)
        let pid = ProcessInfo.processInfo.processIdentifier
        for _ in 0..<60 where !RightKitAXElement.ownWindowCovers(point) {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        XCTAssertTrue(RightKitAXElement.ownWindowCovers(point), "the window never reached the screen")
        XCTAssertFalse(RightKitAXElement.ownWindowCovers(CGPoint(x: point.x + 60, y: point.y)))
        HitView.hits = 0
        let own = await withCheckedContinuation { (done: CheckedContinuation<Bool, Never>) in
            DispatchQueue(label: "own-window-hit-test").async {
                let hit = RightKitAXElement.application(pid: pid).element(atPosition: point)
                done.resume(returning: hit?.pid == pid)
            }
        }
        XCTAssertFalse(own, "the app's own interface must not be read off the main thread")
        XCTAssertGreaterThan(HitView.hits, 0, "the lookup never reached the window, so it proved nothing")
    }
}
#endif
