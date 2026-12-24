import XCTest
@testable import RightKitPresentation

final class ValueFormatTests: XCTestCase {
    func testDecimalBytesRoundingIsChosen() {
        XCTAssertEqual(ValueFormat.decimalBytes(999), "999 B")
        XCTAssertEqual(ValueFormat.decimalBytes(1250), "1.2 KB")
        XCTAssertEqual(ValueFormat.decimalBytes(1250, halfUp: true), "1.3 KB")
        XCTAssertEqual(ValueFormat.decimalBytes(123_400_000), "123 MB")
        XCTAssertEqual(ValueFormat.splitUnit("1.2 GB").unit, "GB")
        XCTAssertEqual(ValueFormat.splitUnit("—").number, "—")
    }

    func testElapsedStepsRoundDown() {
        XCTAssertEqual(ElapsedStep(seconds: -5), .seconds(0))
        XCTAssertEqual(ElapsedStep(seconds: 119), .minutes(1))
        XCTAssertEqual(ElapsedStep(seconds: 86399), .hours(23))
        XCTAssertEqual(ElapsedStep(seconds: 172_800), .days(2))
    }

    func testTextCuts() {
        XCTAssertEqual(CompactText.middle("abcdefghij", limit: 6), "abc…ij")
        XCTAssertEqual(CompactText.middle("abc", limit: 6), "abc")
        XCTAssertEqual(CompactText.capitalized("nOMINAL", lowercasingRest: true), "Nominal")
        XCTAssertEqual(CompactText.capitalized("work"), "Work")
    }
}

final class ValueFormatTextTests: XCTestCase {
    func testSignedBytesCarryASignAndRoundHalfUp() {
        XCTAssertEqual(ValueFormat.signedBytes(1250), "+1.3 KB")
        XCTAssertEqual(ValueFormat.signedBytes(-1250), "\u{2212}1.3 KB")
        XCTAssertEqual(ValueFormat.signedBytes(0), "+0 B")
    }

    func testPlurals() {
        XCTAssertEqual(ValueFormat.plural(1, "item"), "1 item")
        XCTAssertEqual(ValueFormat.plural(0, "item"), "0 items")
        XCTAssertEqual(ValueFormat.plural(2, "match"), "2 matches")
    }

    func testTrimmedNumbers() {
        XCTAssertEqual(ValueFormat.trimmed(3), "3")
        XCTAssertEqual(ValueFormat.trimmed(3.5), "3.5")
        XCTAssertEqual(ValueFormat.trimmed(-0.0), "0")
    }

    func testRecentTimeStepsRoundToTheNearestUnit() {
        let wording = ValueAgoWording(justNow: "now", minutes: { "\($0)m" }, hours: { "\($0)h" })
        let now = Date(timeIntervalSince1970: 1_000_000)
        func ago(_ back: Double) -> String { ValueFormat.ago(1_000_000 - back, now: now, wording: wording) }
        XCTAssertEqual(ago(-10), "now")
        XCTAssertEqual(ago(89), "now")
        XCTAssertEqual(ago(90), "2m")
        XCTAssertEqual(ago(3600), "1h")
        XCTAssertEqual(ago(86400), ValueFormat.monthDay(1_000_000 - 86400))
    }

    func testFractionsAreHeldAndSplitTextKeepsItsUnit() {
        XCTAssertEqual(ValueFormat.clamped(-1), 0)
        XCTAssertEqual(ValueFormat.clamped(2), 1)
        XCTAssertEqual(ValueFormat.clamped(.nan), 0)
        XCTAssertEqual(ValueFormat.splitUnit("1.2 GB").number, "1.2")
        XCTAssertEqual(CompactText.capitalized(""), "")
    }
}
