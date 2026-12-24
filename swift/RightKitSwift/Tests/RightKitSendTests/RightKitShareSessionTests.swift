#if os(macOS)
import XCTest
@testable import RightKitSend

final class RightKitShareSessionTests: XCTestCase {
    private func transfer(_ direction: String, _ state: String, extra: String = "") throws -> RightKitShareTransfer {
        let json = #"{"id":"t","direction":"\#(direction)","peer":"p","state":"\#(state)","totalBytes":4,"doneBytes":1,"filesTotal":0,"filesDone":0\#(extra)}"#
        return try JSONDecoder().decode(RightKitShareTransfer.self, from: Data(json.utf8))
    }

    func testOutcomeOfAFinishedTransfer() throws {
        XCTAssertEqual(RightKitShareOutcome(try transfer("receive", "done", extra: #","message":"hi","clipboard":true"#)),
                       .clipboardText("hi"))
        XCTAssertEqual(RightKitShareOutcome(try transfer("receive", "done", extra: #","message":"hi""#)), .message("hi"))
        XCTAssertEqual(RightKitShareOutcome(try transfer("send", "done")), .sent(count: 1))
        XCTAssertEqual(RightKitShareOutcome(try transfer("receive", "failed", extra: #","retryable":true"#)),
                       .failed(retry: false))
        XCTAssertNil(RightKitShareOutcome(try transfer("send", "cancelled")))
        XCTAssertEqual(try transfer("send", "active").fraction, 0.25)
    }

    func testStageOfASend() throws {
        XCTAssertEqual(RightKitShareSendStage(nil), .waiting(canCancel: false))
        XCTAssertEqual(RightKitShareSendStage(try transfer("send", "waiting")), .waiting(canCancel: true))
        XCTAssertEqual(RightKitShareSendStage(try transfer("send", "done")), .done(count: 1))
        XCTAssertEqual(RightKitShareSendStage(try transfer("send", "failed")), .failed(canRetry: false))
        XCTAssertNil(try transfer("send", "active").fileStep)
    }

    @MainActor
    func testShelfReadsTheOldPathListAndKeepsTheNewestFirst() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let shelf = folder.appendingPathComponent("shelf.json")
        try Data(#"["/a","/b"]"#.utf8).write(to: shelf)
        let history = RightKitShareHistory(lastURL: folder.appendingPathComponent("last.json"), shelfURL: shelf,
                                           textCap: 4, tileCap: 2, truncatedMark: "~")
        history.load()
        XCTAssertEqual(history.entries.map(\.path), ["/a", "/b"])
        XCTAssertEqual(history.capped("abcdef"), "abcd~")
        history.rememberShelf(files: ["/c"], from: "p")
        XCTAssertEqual(history.entries.map(\.path), ["/c", "/a"])
    }
}
#endif
