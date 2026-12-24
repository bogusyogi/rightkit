import XCTest
import RightKitPresentation

final class ClockFormatTests: XCTestCase {
    func testLimitsLineRoundsAndAddsTheAge() {
        XCTAssertEqual(
            ValueFormat.limitsLine(
                "Work", limits: [("5h", 40.4), ("7d", 1.5)], noReading: "no reading", ageSuffix: " (old)"),
            "Work: 5h 40%, 7d 2% (old)")
        XCTAssertEqual(
            ValueFormat.limitsLine("Work", limits: [], noReading: "no reading", ageSuffix: " (old)"),
            "Work: no reading")
    }

    func testHourAndMinuteCarryNoSeconds() {
        XCTAssertEqual(ValueFormat.hourMinute(ms: 0), ValueFormat.hourMinute(ms: 59_000))
        XCTAssertNotEqual(ValueFormat.hourMinute(ms: 0), ValueFormat.hourMinute(ms: 60_000))
    }
}
