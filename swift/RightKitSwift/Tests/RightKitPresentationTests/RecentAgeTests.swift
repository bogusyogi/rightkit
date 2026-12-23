import XCTest
@testable import RightKitPresentation

final class RecentAgeTests: XCTestCase {
    func testAgeSteps() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-59), now: now), .justNow)
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-60), now: now), .minutes(1))
        XCTAssertEqual(RightKitRecentAge(from: now.addingTimeInterval(-7200), now: now), .hours(2))
    }

    func testOnlyHostedAddressesHaveAPath() {
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/a?b=1"), "/a?b=1")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "https://example.com/"), "")
        XCTAssertEqual(RightKitURLDisplay.pathAndQuery(of: "plain text"), "")
    }
}
