#if os(macOS)
import RightKitEngineClient
import XCTest
@testable import RightKitApprovals

@MainActor
private final class Counts {
    var asked = 0
    var sent = 0
    var waiting: [ElevatedMoveFlow.Request?] = []
}

private struct NotTaken: Error {}

final class ElevatedMoveFlowTests: XCTestCase {
    @MainActor
    func testAFailedReportIsSentAgainWithoutAskingAgain() async {
        let counts = Counts()
        let flow = ElevatedMoveFlow(
            engine: HostEngineLink(healthy: { false }, note: { _ in }, makeEngine: { fatalError() }),
            helperEnabled: { true },
            confirm: { _ in
                counts.asked += 1
                return false
            },
            move: { _ in [] })
        let request = ElevatedMoveFlow.Request(["request": ["id": 1, "paths": ["/x"]] as [String: Any]])
        counts.waiting = [request, request, nil]
        for _ in 0..<2 {
            await flow.serve(
                next: { counts.waiting.removeFirst() },
                complete: { _ in
                    counts.sent += 1
                    if counts.sent == 1 { throw NotTaken() }
                })
        }
        XCTAssertEqual(counts.asked, 1)
        XCTAssertEqual(counts.sent, 2)
    }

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
