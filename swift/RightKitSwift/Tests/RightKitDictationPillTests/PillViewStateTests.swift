#if os(macOS)
import Foundation
import XCTest
@testable import RightKitDictationPill

final class PillViewStateTests: XCTestCase {
    private func item(raw: String?) throws -> RightKitPillClipboardItem {
        var wire: [String: String] = ["delivery_id": "1", "transcript": "Polished."]
        wire["raw_transcript"] = raw
        return try JSONDecoder().decode(RightKitPillClipboardItem.self, from: JSONSerialization.data(withJSONObject: wire))
    }

    func testPolishTogglesBetweenRawAndPolished() throws {
        let item = try item(raw: "raw words")
        var draft = RightKitPillClipDraft()
        draft.reset(to: item)
        XCTAssertTrue(RightKitPillClipDraft.canTogglePolish(item))
        draft.togglePolish(item)
        XCTAssertTrue(draft.showsRaw(of: item))
        draft.togglePolish(item)
        XCTAssertEqual(draft.text, "Polished.")
        draft.reset(to: nil)
        XCTAssertEqual(draft.text, "")
    }

    func testNoToggleWithoutADifferentRawTranscript() throws {
        XCTAssertFalse(RightKitPillClipDraft.canTogglePolish(try item(raw: nil)))
        XCTAssertFalse(RightKitPillClipDraft.canTogglePolish(try item(raw: " Polished.\n")))
    }

    func testBarHeightIsClampedAndWindowIsCentred() {
        XCTAssertEqual(RightKitPillLevelBars.height(level: -1, minimum: 3, travel: 16), 3)
        XCTAssertEqual(RightKitPillLevelBars.height(level: 2, minimum: 3, travel: 16), 19)
        XCTAssertEqual(RightKitPillLevelBars.centered([0, 1, 2, 3, 4], count: 3), [1, 2, 3])
        XCTAssertEqual(RightKitPillLevelBars.centered([0, 1], count: 3), [0, 1])
    }
}
#endif
