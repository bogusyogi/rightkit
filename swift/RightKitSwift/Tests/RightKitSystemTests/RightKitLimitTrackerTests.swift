import XCTest
@testable import RightKitSystem

final class RightKitLimitTrackerTests: XCTestCase {
    private func reading(_ fraction: Double) -> [RightKitLimitReading] {
        [RightKitLimitReading(windowID: "w", usedFraction: fraction,
                              resetsAt: nil, isExhausted: fraction >= 1)]
    }

    func testTheFirstReadingIsSilentAndAMutedOneIsReportedLater() {
        var tracker = RightKitLimitTracker()
        XCTAssertTrue(tracker.observe("a", windows: reading(0.5), muted: false).isEmpty)
        XCTAssertTrue(tracker.observe("a", windows: reading(1), muted: true).isEmpty)
        XCTAssertEqual(tracker.observe("a", windows: reading(1), muted: false).count, 1)
        XCTAssertTrue(tracker.observe("a", windows: reading(1), muted: false).isEmpty)
    }

    func testAnEntryThatNoLongerDecodesIsDroppedAlone() {
        struct Entry: Codable { let n: Int }
        let defaults = UserDefaults(suiteName: "rightkit.reading-archive")!
        defaults.set(Data(#"[{"n":1},{"n":"x"}]"#.utf8), forKey: "k")
        let archive = RightKitReadingArchive<Entry>(defaults: defaults, key: "k",
                                                    backoffKey: "b", primarySource: "p")
        XCTAssertEqual(archive.load().map(\.n), [1])
        defaults.removeObject(forKey: "k")
    }
}
