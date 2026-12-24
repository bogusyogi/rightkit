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

    func testUndoPutsAClipBackWhenTheKeyCannotBeRead() throws {
        let clips = ClipSeal(
            ClipSealConfiguration(
                magic: Data("TEST1".utf8), service: "test.clips", account: "history-key",
                logSubsystem: "test", logCategory: "clips"),
            store: AppleCredentialStore(service: "test.clips", backend: UnreadableBackend()))
        clips.setEnabled(false)
        XCTAssertEqual(clips.prepare(dir: dir, owner: true), .ready)
        ClipDisk.ensureLayout(dir)
        let file = ClipDisk.payloadURL(dir, "a", "txt")
        try clips.write(Data("kept".utf8), to: file)
        clips.setEnabled(true)

        let disk = ClipDisk(seal: clips, defaultBoardColour: "#000000")
        let item = ClipItem(id: "a", kind: .text, preview: "kept", createdAt: 1, lastUsedAt: 1)
        let undo = ClipUndo(items: [item], boardPositions: [:])
        disk.stash(ids: ["a"], dir: dir, undo: undo)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        disk.restore(undo, dir: dir)
        XCTAssertEqual(try Data(contentsOf: file), Data("kept".utf8))
    }

    func testDeleteLeavesAFileThatCannotBeRead() throws {
        let clips = seal(InMemoryAppleCredentialBackend())
        ClipDisk.ensureLayout(dir)
        let file = ClipDisk.payloadURL(dir, "a", "txt")
        try Data("kept".utf8).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: file.path)

        let undo = ClipUndo(items: [], boardPositions: [:])
        ClipDisk(seal: clips, defaultBoardColour: "#000000").stash(ids: ["a"], dir: dir, undo: undo)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
    }

    func testASecondProcessDoesNotMakeAKey() {
        let clips = seal(InMemoryAppleCredentialBackend())
        clips.setEnabled(false)
        XCTAssertEqual(clips.prepare(dir: dir, owner: false), .ready)
        clips.setEnabled(true)
        XCTAssertThrowsError(try clips.write(Data("x".utf8), to: ClipDisk.indexURL(dir)))
    }
}

/// A Keychain that refuses the app, as for one signed without an access group.
private final class UnreadableBackend: AppleCredentialBackend {
    func status() -> Result<String?, AppleCredentialError> { .failure(.missingEntitlement) }
    func read(service: String, account: String, scope: AppleCredentialScope) -> Result<Data?, AppleCredentialError> {
        .failure(.missingEntitlement)
    }
    func exists(service: String, account: String, scope: AppleCredentialScope) -> Result<Bool, AppleCredentialError> {
        .failure(.missingEntitlement)
    }
    func write(_ data: Data, service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
        .failure(.missingEntitlement)
    }
    func delete(service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
        .failure(.missingEntitlement)
    }
}
#endif
