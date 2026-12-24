#if os(macOS)
import XCTest
@testable import RightKitSend

final class RightKitShareRulesTests: XCTestCase {
    private func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try JSONDecoder().decode(type, from: Data(json.utf8))
    }

    func testNamedRouteIsOnlyWhatTheEngineNamed() throws {
        let relay = try decode(RightKitShareDevice.self, #"{"fingerprint":"a","alias":"a","path":"relay"}"#)
        let unnamed = try decode(RightKitShareDevice.self, #"{"fingerprint":"b","alias":"b"}"#)
        XCTAssertEqual(relay.namedRoute, .relay)
        XCTAssertNil(unnamed.namedRoute)
    }

    func testChatRows() throws {
        XCTAssertEqual(try decode(RightKitShareChat.self, #"{"enabled":false,"links":[{"device":"d"}]}"#).rows, [.off])
        let chat = try decode(RightKitShareChat.self, #"""
            {"links":[{"device":"a","chats":2,"lastOkMs":5},{"device":"b","error":"x","lastErrorMs":7}],
             "activity":{"sentMs":9,"receivedMs":1,"lastOutcome":"refused"}}
            """#)
        XCTAssertEqual(chat.rows, [
            .linked(device: "a", chats: 2, okMs: 5), .unreachable(device: "b", sinceMs: 7),
            .lastFailed(outcome: "refused", sentMs: 9),
        ])
        XCTAssertEqual(chat.rows.map(\.id), ["agent:a", "agent:b", RightKitShareCell.failedMessageRowID])
        let delivered = try decode(RightKitShareChat.self,
                                   #"{"activity":{"sentMs":9,"receivedMs":1,"lastOutcome":"delivered"}}"#)
        XCTAssertEqual(delivered.rows, [])
    }

    func testSavedFolderNameOfAnIncomingRequest() throws {
        func request(_ extra: String) throws -> RightKitShareIncoming {
            try decode(RightKitShareIncoming.self,
                       #"{"id":"i","from":"f","fileCount":1,"totalBytes":1\#(extra)}"#)
        }
        XCTAssertEqual(try request(#","isMessage":false"#).savedFolderName(saveFolder: "/a/In", unverified: "Q"), "In")
        XCTAssertEqual(try request(#","isMessage":false,"verified":false"#)
            .savedFolderName(saveFolder: "/a/In", unverified: "Q"), "Q")
        XCTAssertNil(try request(#","isMessage":true"#).savedFolderName(saveFolder: "/a/In", unverified: "Q"))
    }

    func testBoxAvailability() throws {
        let online = try decode(RightKitShareDevice.self, #"{"fingerprint":"a","alias":"a"}"#)
        let offline = try decode(RightKitShareDevice.self, #"{"fingerprint":"b","alias":"b","protocol":"mesh"}"#)
        let box = RightKitShareBox(device: online, isDefault: true, queues: false)
        XCTAssertEqual(box.availability(clipboardReady: true), .default)
        XCTAssertEqual(box.availability(clipboardReady: false), .disabled)
        XCTAssertFalse(box.takesPaste(clipboardReady: false))
        let away = RightKitShareBox(device: offline, isDefault: false, queues: true)
        XCTAssertEqual(away.availability(clipboardReady: true), .offline)
        XCTAssertTrue(away.takesPaste(clipboardReady: true))
    }

    @MainActor
    func testAFlashComesBeforeChatTraffic() throws {
        let ring = RightKitShareRing(flashWindow: 60, chatWindow: 60)
        let now = Date().timeIntervalSince1970 * 1000
        let held = try decode(RightKitShareChatActivity.self,
                              #"{"sentMs":\#(now),"receivedMs":0,"lastOutcome":"held"}"#)
        XCTAssertNil(ring.light(held, showsChat: false))
        XCTAssertEqual(ring.light(held, showsChat: true)?.subject, .messageSent)
        XCTAssertEqual(ring.light(held, showsChat: true)?.waitingFor, "held")
        ring.flash("done")
        XCTAssertEqual(ring.light(held, showsChat: false)?.subject, .flashed("done"))
    }

    @MainActor
    func testReceivedFilesAreThoseStillOnDisk() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let kept = folder.appendingPathComponent("kept.txt")
        try Data("x".utf8).write(to: kept)
        let history = RightKitShareHistory(lastURL: folder.appendingPathComponent("last.json"),
                                           shelfURL: folder.appendingPathComponent("shelf.json"),
                                           textCap: 16, tileCap: 8, truncatedMark: "~")
        history.rememberShelf(files: [kept.path, "/no/such/file"], from: "p")
        history.rememberShelf(text: "hello", from: "p")
        XCTAssertEqual(history.receivedFiles.map(\.path), [kept.path])
        XCTAssertNotNil(history.receivedFiles.first?.receivedAt)
        XCTAssertEqual(RightKitSharePasteboard.existing([kept.path, "/no/such/file"]).map(\.path), [kept.path])
    }
}
#endif
