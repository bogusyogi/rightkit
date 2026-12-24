import XCTest
import RightKitPresentation

final class PassedTimeTests: XCTestCase {
    func testStepsRoundDown() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        func step(_ seconds: Double) -> RightKitPassedTime { RightKitPassedTime(since: now.addingTimeInterval(-seconds), now: now) }
        XCTAssertEqual(step(-5), .justNow)
        XCTAssertEqual(step(59), .justNow)
        XCTAssertEqual(step(119), .minutes(1))
        XCTAssertEqual(step(3_600), .hours(1))
        XCTAssertEqual(step(86_400 * 9), .days(9))
    }
}
