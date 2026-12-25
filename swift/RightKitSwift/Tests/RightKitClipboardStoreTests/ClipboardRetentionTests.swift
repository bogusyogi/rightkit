#if os(macOS)
import XCTest
import RightKitClipboardStore

/// What retention removes: unpinned items past their age, the oldest items over the count, byte or screenshot
/// caps, and never a pinned or boarded item. Plans are computed from items; nothing is stored.
final class ClipboardRetentionTests: XCTestCase {
    private let now: Double = 1_800_000_000
    private let day: Double = 86_400
    private let mebibyte = 1024 * 1024

    private func item(
        _ id: String,
        lastUsedDaysAgo: Double = 0,
        size: Int = 10,
        pinned: Bool = false,
        boards: [String] = [],
        lane: ClipLane = .main
    ) -> ClipItem {
        ClipItem(
            id: id, kind: .text, preview: id, createdAt: now - lastUsedDaysAgo * day,
            lastUsedAt: now - lastUsedDaysAgo * day, pinned: pinned, boards: boards, size: size, lane: lane)
    }

    private func plan(
        _ items: [ClipItem],
        maxItems: Int = 500,
        maxMB: Int = 200,
        maxAgeDays: Int = 0,
        screenshotHours: Int = 0
    ) -> ClipRetention.Plan {
        let limits = ClipRetention.Limits(
            maxItems: maxItems, maxMB: maxMB, maxAgeDays: maxAgeDays, screenshotHours: screenshotHours)
        return ClipRetention.plan(items: items, thumbs: [:], limits: limits, now: now)
    }

    func testUnpinnedItemOlderThanTheAgeLimitIsEvicted() {
        let result = plan(
            [item("old", lastUsedDaysAgo: 31), item("recent", lastUsedDaysAgo: 2)],
            maxAgeDays: 30)
        XCTAssertEqual(result.evict, ["old"])
    }

    func testPinnedAndBoardedItemsSurviveTheAgeLimit() {
        let result = plan(
            [
                item("pinned", lastUsedDaysAgo: 90, pinned: true),
                item("boarded", lastUsedDaysAgo: 90, boards: ["work"]),
                item("stale", lastUsedDaysAgo: 90),
            ],
            maxAgeDays: 30)
        XCTAssertEqual(result.evict, ["stale"])
    }

    func testCountLimitEvictsTheLeastRecentlyUsedItems() {
        let result = plan(
            [item("a", lastUsedDaysAgo: 3), item("b", lastUsedDaysAgo: 2), item("c", lastUsedDaysAgo: 1)],
            maxItems: 2)
        XCTAssertEqual(result.evict, ["a"])
    }

    func testCountLimitNeverEvictsProtectedItems() {
        let result = plan(
            [
                item("pinned", lastUsedDaysAgo: 5, pinned: true),
                item("b", lastUsedDaysAgo: 2),
                item("c", lastUsedDaysAgo: 1),
            ],
            maxItems: 1)
        XCTAssertEqual(result.evict, ["b"])
    }

    func testByteLimitEvictsOldestUntilTheTotalFits() {
        let result = plan(
            [
                item("a", lastUsedDaysAgo: 3, size: 600_000),
                item("b", lastUsedDaysAgo: 2, size: 600_000),
                item("c", lastUsedDaysAgo: 1, size: 600_000),
            ],
            maxMB: 1)
        XCTAssertEqual(result.evict, ["a", "b"])
    }

    func testScreenshotLaneCapEvictsItsOldestScreenshot() {
        let sixtyMegabytes = 60 * mebibyte
        let result = plan(
            [
                item("shot-old", lastUsedDaysAgo: 2, size: sixtyMegabytes, lane: .screenshot),
                item("shot-new", lastUsedDaysAgo: 1, size: sixtyMegabytes, lane: .screenshot),
            ])
        XCTAssertEqual(result.evict, ["shot-old"])
    }

    func testScreenshotsExpireOnTheirOwnClock() {
        let result = plan(
            [
                item("shot", lastUsedDaysAgo: 1.1, lane: .screenshot),
                item("text", lastUsedDaysAgo: 1.1),
            ],
            maxAgeDays: 30,
            screenshotHours: 24)
        XCTAssertEqual(result.evict, ["shot"])
    }

    func testProtectedItemsOverTheByteCapAreReported() {
        let result = plan(
            [item("pinned", lastUsedDaysAgo: 1, size: 2 * mebibyte, pinned: true)],
            maxMB: 1)
        XCTAssertTrue(result.evict.isEmpty)
        XCTAssertEqual(result.protectedOverCap, 2 * mebibyte)
    }
}
#endif
