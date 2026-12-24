#if os(macOS)
import XCTest
@testable import RightKitHotkeys

@MainActor
final class TapFeaturesTests: XCTestCase {
    func testNothingWantedStopsEveryFeatureAndReportsOnce() {
        var stops = 0
        var changes = 0
        let feature = RightKitAccessibleFeatures.Feature(
            isWanted: { false }, sync: { _ in .settled }, stop: { stops += 1 })
        let features = RightKitAccessibleFeatures([feature, feature], state: { "" }, onChange: { changes += 1 })
        features.reconcile()
        features.reconcile()
        XCTAssertEqual(stops, 4)
        XCTAssertEqual(changes, 1)
    }

    func testAnUnwantedTapIsNeverStarted() {
        let hub = RightKitWatchedEventTap(location: .cgSessionEventTap, events: [.keyDown], onNotice: { _ in })
        var resets = 0
        let features = RightKitTapFeatures(hub: hub, features: [
            .init("a", priority: 1, isWanted: { false }, handler: { _, _ in .pass }, reset: { resets += 1 }),
        ])
        XCTAssertTrue(features.sync())
        XCTAssertFalse(features.isRunning)
        XCTAssertEqual(resets, 1)
    }
}
#endif
