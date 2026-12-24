import XCTest
@testable import RightKitPresentation

final class RecentAgeTests: XCTestCase {
    func testAgeSteps() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-59), now: now), .justNow)
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-60), now: now), .minutes(1))
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-7200), now: now), .hours(2))
    }

    func testCompactAgeSteps() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        let ages = [-5.0, 59, 60, 3600, 172_800].map { RightKitCompactAge.text(ms: 1_000_000_000 - $0 * 1000, now: now) }
        XCTAssertEqual(ages, ["0s", "59s", "1m", "1h", "2d"])
    }

    func testACardPreviewFallsBackToTheRawText() {
        let long = CompactText.preview("one two three", limit: 8, full: 100, expanded: false)
        XCTAssertTrue(long.canExpand)
        XCTAssertEqual(CompactText.preview("one two three", limit: 8, full: 100, expanded: true).body, "one two three")
        XCTAssertEqual(CompactText.preview("---", limit: 8, full: 100, expanded: false).body, "---")
    }

    func testOnlyHostedAddressesHaveAPath() {
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/a?b=1"), "/a?b=1")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/"), "")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "plain text"), "")
    }
}
