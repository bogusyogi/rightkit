#if os(macOS)
import XCTest
@testable import RightKitSystem

final class RightKitExhaustedRetryTests: XCTestCase {
    func testQuickRetriesDoubleThenOneADay() {
        let delays = (0 ... 5).map { RightKitExhaustedRetry.delay(afterRetries: $0, base: 120) }
        XCTAssertEqual(delays, [120, 240, 480, 86_400, 86_400, 86_400])
    }

    func testTheWaitIsSaidInTheLargestWholeUnit() {
        let now = Date(timeIntervalSince1970: 0)
        XCTAssertEqual(RightKitExhaustedRetry.wait(until: now.addingTimeInterval(86_400), now: now), "24 h")
        XCTAssertEqual(RightKitExhaustedRetry.wait(until: now.addingTimeInterval(120), now: now), "2 min")
        XCTAssertEqual(RightKitExhaustedRetry.wait(until: now.addingTimeInterval(30), now: now), "30 s")
    }
}
#endif
