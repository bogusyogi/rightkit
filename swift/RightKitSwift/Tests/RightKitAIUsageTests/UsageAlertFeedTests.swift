#if os(macOS)
import RightKitSystem
import XCTest
@testable import RightKitAIUsage

final class UsageAlertFeedTests: XCTestCase {
    func testEachAlertKindFollowsItsOwnChoices() {
        XCTAssertEqual(UsageAlertKind.reset.alertKind, .usageResetNotice)
        XCTAssertEqual(UsageAlertKind.sessionLimitReached.alertKind, .sessionLimit)
        XCTAssertEqual(UsageAlertKind.weeklyLimitReached.alertKind, .weeklyLimit)
    }

    private func reading(_ id: String, _ kind: UsageSourceKind) -> UsageSnapshot {
        UsageSnapshot(id: id, displayName: id, glyphName: id, fidelity: .official, status: .ok, windows: [],
                      kind: kind)
    }

    func testMachineReadingsAreLeftOutAndAnUnchangedSetIsNotRepeated() {
        var feed = UsageAlertFeed()
        let gauge = reading("a", .usage)
        XCTAssertEqual(feed.admit([gauge, reading("disk", .system)], paced: false), [gauge])
        XCTAssertNil(feed.admit([gauge], paced: false))
        XCTAssertEqual(feed.admit([gauge], paced: true), [gauge])
    }
}
#endif
