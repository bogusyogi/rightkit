#if os(macOS)
import XCTest
import RightKitHotkeys

@MainActor
final class HotkeyConflictTests: XCTestCase {
    func testStoredAnswers() {
        let answers = RightKitHotkeyConflictAnswers(takeOver: "mine", yield: "theirs")
        XCTAssertEqual(answers.choice("mine"), .takeOver)
        XCTAssertEqual(answers.choice("theirs"), .yield)
        XCTAssertEqual(answers.choice(""), .ask)
    }

    func testTheOfferIsTheFirstFreeOtherKey() {
        let question = RightKitHotkeyConflictQuestion<String>(alternatives: ["a", "b", "c"]) { key in
            key == "b" ? [RightKitHotkeyHolder(name: "Other", source: "running")] : []
        }
        XCTAssertEqual(question.alternative(to: "a"), "c")
        XCTAssertEqual(question.alternative(to: "x"), "a")
    }
}
#endif
