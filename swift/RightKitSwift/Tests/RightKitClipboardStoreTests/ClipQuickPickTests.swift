#if os(macOS)
import XCTest
@testable import RightKitClipboardStore

final class ClipQuickPickTests: XCTestCase {
    func testPinnedItemsComeFirstAndConcealedOnesNever() {
        func item(_ id: String, pinned: Bool = false, concealed: Bool = false) -> ClipItem {
            ClipItem(id: id, kind: .text, preview: "\(id) text\nmore", createdAt: 0, lastUsedAt: 0,
                     pinned: pinned, concealed: concealed)
        }
        let items = [item("a"), item("b", concealed: true), item("c", pinned: true), item("d")]
        XCTAssertEqual(ClipItem.quickPicks(from: items, limit: 2).map(\.id), ["c", "a"])
        XCTAssertEqual(item("a").hint(orNamed: "Text", limit: 3), "a t")
        XCTAssertEqual(ClipItem(id: "e", kind: .text, preview: "", createdAt: 0, lastUsedAt: 0).hint(orNamed: "Text"), "Text")
    }
}
#endif
