import Foundation
import XCTest
@testable import RightKitStore

final class RecordingFlagStoreTests: XCTestCase {
    func testActiveStaleAndCleared() throws {
        let suite = NSTemporaryDirectory() + "recording-flag-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let keys = RecordingFlagKeys(active: "a", activeSince: "s", micLevel: "l", micLevelAt: "t", process: "p")
        let store = RecordingFlagStore(defaults: defaults, keys: keys, staleAfter: 60, maxActiveAge: 600)
        XCTAssertEqual(store.activityState, .off)
        store.setActive(true)
        XCTAssertTrue(store.activityState.isLive)
        store.resetStale()
        XCTAssertTrue(store.activityState.isLive)
        defaults.set(Date(timeIntervalSinceNow: -120), forKey: "s")
        XCTAssertTrue(store.activityState.isStale)
        store.saveMicLevel(2, processHandle: "app#1")
        XCTAssertEqual(store.micLevel, 1)
        store.resetStale()
        XCTAssertEqual(store.activityState, .off)
        XCTAssertNil(store.micLevel)
        XCTAssertNil(defaults.object(forKey: "p"))
    }
}
