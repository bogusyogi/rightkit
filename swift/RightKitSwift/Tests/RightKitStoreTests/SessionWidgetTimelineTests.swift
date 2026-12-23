#if canImport(WidgetKit)
import Foundation
import XCTest
@testable import RightKitStore

final class SessionWidgetTimelineTests: XCTestCase {
    func testAnUnreadableSnapshotShowsEmptyWithTheMessage() throws {
        let suite = "rightkit.tests.widget.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let provider = SessionWidgetTimelineProvider(
            store: SessionWidgetSnapshotStore(
                appGroupIdentifier: suite, snapshotKey: "new", legacySnapshotKey: "old", reloadTimelines: {}),
            unavailableMessage: "unavailable")
        XCTAssertNil(provider.entry(at: Date(), defaults: defaults).errorMessage)
        defaults.set(Data("no".utf8), forKey: "old")
        let entry = provider.entry(at: Date(), defaults: defaults)
        XCTAssertEqual(entry.errorMessage, "unavailable")
        XCTAssertEqual(entry.snapshot, .empty)
    }
}
#endif
