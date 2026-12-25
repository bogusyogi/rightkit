#if os(macOS)
import XCTest
@testable import RightKitApprovals

final class ElevatedMoveFlowTests: XCTestCase {
    func testWithNoAnswerOnlyWhatIsGoneCountsAsMoved() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let kept = folder.appendingPathComponent("kept").path
        XCTAssertTrue(FileManager.default.createFile(atPath: kept, contents: nil))
        let gone = folder.appendingPathComponent("gone").path
        XCTAssertEqual(ElevatedMoveFlow.gone([kept, gone]), [gone])
    }
}
#endif
