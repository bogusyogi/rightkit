#if os(macOS)
import XCTest
@testable import RightKitTextExpansion

final class TextExpanderTests: XCTestCase {
    func testAKeywordNeedsASignAndTwoCharacters() {
        let found = RightKitTextExpander.triggers([";ab", "ab", ";", "; x", "a;", "--x"])
        XCTAssertEqual(found, [Array(";ab")])
    }

    func testAKeywordThatBeginsALongerOneIsDropped() {
        XCTAssertEqual(RightKitTextExpander.triggers([";a", ";ab", ";ab"]), [Array(";ab")])
    }
}
#endif
