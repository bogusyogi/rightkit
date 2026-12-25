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

    func testOnlyAMissingAnswerIsReportedAsStillRunning() {
        let gone = "/nonexistent-\(UUID().uuidString)"
        let late = ElevatedMoveFlow.report(id: 1, paths: [gone, "/"], approved: true, moved: nil)
        XCTAssertEqual(late["stillRunning"] as? Bool, true)
        XCTAssertEqual(late["moved"] as? [String], [gone])

        let answered = ElevatedMoveFlow.report(id: 1, paths: [gone], approved: true, moved: [])
        XCTAssertNil(answered["stillRunning"])
        XCTAssertEqual(answered["moved"] as? [String], [])

        let declined = ElevatedMoveFlow.report(id: 1, paths: [gone], approved: false, moved: nil)
        XCTAssertNil(declined["stillRunning"])
        XCTAssertEqual(declined["moved"] as? [String], [])
    }
}
#endif
