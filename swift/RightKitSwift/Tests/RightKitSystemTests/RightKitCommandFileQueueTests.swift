import Foundation
import XCTest
@testable import RightKitSystem

final class RightKitCommandFileQueueTests: XCTestCase {
    func testPendingIsOrderedAndResultsKeepTheName() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let queue = RightKitCommandFileQueue(directory: folder)
        queue.prepare()
        for name in ["2.json", "1.json", "x.tmp"] {
            try Data("{}".utf8).write(to: folder.appendingPathComponent(name))
        }
        XCTAssertEqual(queue.pending().map(\.lastPathComponent), ["1.json", "2.json"])
        XCTAssertTrue(queue.writeResult(for: folder.appendingPathComponent("1.json"), ["status": "applied"]))
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.appendingPathComponent("results/1.json").path))
    }
}
