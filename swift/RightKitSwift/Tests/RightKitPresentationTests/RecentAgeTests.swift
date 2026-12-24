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

    func testElapsedRoundsToMinutes() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        func elapsed(_ seconds: TimeInterval) -> RightKitElapsed { RightKitElapsed(from: now - seconds, now: now) }
        XCTAssertEqual([elapsed(44), elapsed(45), elapsed(95)], [.justNow, .minutes(1), .minutes(2)])
        XCTAssertEqual(elapsed(5400), .hours(1, minutes: 30))
    }

    func testTimeUntilCountsDownOrGivesADate() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        func until(_ seconds: TimeInterval, remaining: Bool = false) -> RightKitTimeUntil {
            RightKitTimeUntil(now + seconds, now: now, remaining: remaining)
        }
        XCTAssertEqual([until(0), until(0.2), until(90)], [.past, .seconds(1), .minutes(2)])
        XCTAssertEqual(until(3 * 3600 + 1200, remaining: true), .hours(3, minutes: 20))
        XCTAssertEqual(until(75 * 3600, remaining: true), .days(3, hours: 3))
        XCTAssertEqual([until(7200), until(8 * 86_400)], [.date(template: "E j:mm"), .date(template: "MMM d")])
    }

    func testClockTemplateNamesTheDayFromTheNextOne() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "UTC"))
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        func template(_ seconds: TimeInterval) -> String {
            RightKitTimeUntil.clockTemplate(for: now + seconds, now: now, calendar: calendar)
        }
        XCTAssertEqual([template(3600), template(2 * 3600)], ["j:mm", "E j:mm"])
    }

    func testMoneyHasASignOrACode() {
        XCTAssertEqual(ValueFormat.money(12.5, currency: "usd"), "$12.50")
        XCTAssertEqual(ValueFormat.money(3, currency: "CHF"), "CHF 3.00")
    }

    func testOnlyHostedAddressesHaveAPath() {
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/a?b=1"), "/a?b=1")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/"), "")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "plain text"), "")
    }
}
