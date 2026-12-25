#if os(macOS)
import XCTest
@testable import RightKitHotkeys
@testable import RightKitWindowControl

/// The shared tap run as one of the features that need Accessibility.
@MainActor
final class RightKitAccessibleAdaptersTests: XCTestCase {
    private var prepared = 0
    private var resets = 0
    private var wanted = false

    private func taps() -> RightKitTapFeatures {
        let hub = RightKitWatchedEventTap(location: .cgSessionEventTap, events: [.keyDown], onNotice: { _ in })
        return RightKitTapFeatures(hub: hub, features: [
            .init("a", priority: 1, isWanted: { self.wanted }, handler: { _, _ in .pass },
                  reset: { self.resets += 1 }),
        ])
    }

    func testItIsWantedWhileOneOfItsTapFeaturesIs() {
        let feature = taps().accessibleFeature(prepare: {})
        XCTAssertFalse(feature.isWanted())
        wanted = true
        XCTAssertTrue(feature.isWanted())
    }

    func testEachPassPreparesFirstAndAnUnwantedTapSettles() {
        let tap = taps()
        let feature = tap.accessibleFeature(prepare: { self.prepared += 1 })
        XCTAssertEqual(feature.sync(false), .settled)
        XCTAssertEqual(feature.sync(false), .settled)
        XCTAssertEqual(prepared, 2)
        XCTAssertFalse(tap.isRunning)
    }

    /// Whether macOS grants the tap depends on the machine; a refused one holds back the features after it.
    func testAWantedTapSettlesWhenItRunsAndHaltsWhenItIsRefused() {
        let tap = taps()
        let feature = tap.accessibleFeature(prepare: { self.prepared += 1 })
        defer { feature.stop() }
        wanted = true
        let outcome = feature.sync(true)
        XCTAssertEqual(outcome, tap.isRunning ? .settled : .halt)
        XCTAssertEqual(prepared, 1)
    }

    func testStoppingItStopsTheTap() {
        let tap = taps()
        tap.accessibleFeature(prepare: {}).stop()
        XCTAssertEqual(resets, 1)
        XCTAssertFalse(tap.isRunning)
    }
}
#endif
