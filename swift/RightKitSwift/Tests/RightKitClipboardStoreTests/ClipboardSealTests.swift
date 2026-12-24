#if os(macOS)
import RightKitAppleCredentials
import XCTest

@testable import RightKitClipboardStore

/// Sealing turned on in the middle of a session, after a start with it off and nothing sealed on disk.
final class ClipboardSealTests: XCTestCase {
    private var dir = URL(fileURLWithPath: "/")

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("clip-seal-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: dir)
    }

    private func seal(_ backend: InMemoryAppleCredentialBackend) -> ClipSeal {
        ClipSeal(
            ClipSealConfiguration(
                magic: Data("TEST1".utf8), service: "test.clips", account: "history-key",
                logSubsystem: "test", logCategory: "clips"),
            store: AppleCredentialStore(service: "test.clips", backend: backend))
    }

    func testWritesAreKeptAndSealedAfterSealingIsTurnedOn() throws {
        let backend = InMemoryAppleCredentialBackend()
        let clips = seal(backend)
        clips.setEnabled(false)
        XCTAssertEqual(clips.prepare(dir: dir, owner: true), .ready)
        let file = ClipDisk.indexURL(dir)
        try clips.write(Data("plain".utf8), to: file)
        XCTAssertFalse(clips.isSealed(try Data(contentsOf: file)))

        clips.setEnabled(true)
        try clips.write(Data("secret".utf8), to: file)
        XCTAssertTrue(clips.isSealed(try Data(contentsOf: file)))
        XCTAssertEqual(clips.read(file), Data("secret".utf8))

        // The next start reads it with the stored key.
        let next = seal(backend)
        XCTAssertEqual(next.prepare(dir: dir, owner: true), .ready)
        XCTAssertEqual(next.read(file), Data("secret".utf8))
    }

    func testASecondProcessDoesNotMakeAKey() {
        let clips = seal(InMemoryAppleCredentialBackend())
        clips.setEnabled(false)
        XCTAssertEqual(clips.prepare(dir: dir, owner: false), .ready)
        clips.setEnabled(true)
        XCTAssertThrowsError(try clips.write(Data("x".utf8), to: ClipDisk.indexURL(dir)))
    }
}
#endif
