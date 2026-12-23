#if os(macOS)
import XCTest
@testable import RightKitLauncher

final class RightKitCopyBurstTests: XCTestCase {
    private func text(_ value: String) -> [[RightKitBurstPart]] {
        [[(type: .string, data: Data(value.utf8))]]
    }

    func testTextEntriesJoinIntoOneStringByLine() {
        let joined = RightKitPasteBurstQueue.combine([text("a"), text("b")])
        XCTAssertEqual(joined.count, 1)
        XCTAssertEqual(joined[0][0].data, Data("a\nb".utf8))
    }

    func testSelectionDecidesTheNextBatch() {
        let queue = RightKitPasteBurstQueue(marks: [])
        queue.reset([("1", text("a")), ("2", text("b"))])
        XCTAssertEqual(queue.nextBatch()?[0][0].data, Data("a".utf8))
        queue.toggle("2")
        XCTAssertEqual(queue.nextBatch()?[0][0].data, Data("b".utf8))
    }
}
#endif
