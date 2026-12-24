#if os(macOS)
import AppKit
import XCTest

@testable import RightKitSystem

@MainActor
final class RightKitViewerWatchTests: XCTestCase {
    func testBecomingActiveMakesThePublishedStateStaleUntilStopped() {
        var seen: [Bool] = []
        let watch = RightKitViewerWatch(
            visibleName: "test.visible.\(UUID())", hiddenName: "test.hidden.\(UUID())", viewerBundleID: "test.viewer",
            stale: { seen.append($0) })
        watch.start()
        NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(seen, [false])
        watch.stop()
        NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: nil)
        XCTAssertEqual(seen, [false])
    }
}
#endif
