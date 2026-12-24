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
