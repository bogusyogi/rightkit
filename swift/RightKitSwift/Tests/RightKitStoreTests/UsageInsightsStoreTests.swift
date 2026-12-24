import XCTest
@testable import RightKitStore

private struct Spoken: UsageInsightsItem {
    let id = UUID()
    let text = "two words"
    let createdAt: Date
}

final class UsageInsightsStoreTests: XCTestCase {
    /// Weeks follow the person's own clock. A machine set to UTC cannot tell the two apart.
    @MainActor
    func testAWeekStartsAtLocalMondayMidnight() throws {
        let local = Calendar(identifier: .gregorian)
        func at(day: Int, hour: Int, minute: Int) throws -> Date {
            try XCTUnwrap(local.date(from: DateComponents(year: 2026, month: 6, day: day, hour: hour, minute: minute)))
        }
        // 15 June 2026 is a Monday.
        let monday = Spoken(createdAt: try at(day: 15, hour: 0, minute: 30))
        let sunday = Spoken(createdAt: try at(day: 14, hour: 23, minute: 30))
        let store = UsageInsightsStore(defaults: nil, storageKey: "insights")
        let now = try at(day: 15, hour: 12, minute: 0)
        let week = store.snapshot(for: .week, from: [monday, sunday], now: now)
        XCTAssertEqual(week.weekStart, try at(day: 15, hour: 0, minute: 0))
        XCTAssertEqual(week.transcriptCount, 1)
    }
}
