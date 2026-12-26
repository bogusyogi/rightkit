#if os(macOS)
import Darwin
import XCTest
@testable import RightKitPrivilegedTrash

/// Runs unprivileged: ownership is observed as a change of group to another group of the test's user.
final class TrashMoverTests: XCTestCase {
    private var root = ""

    override func setUpWithError() throws {
        // The temporary folder is reached through `/var`, a link the mover refuses.
        let made = NSTemporaryDirectory() + "trash-" + UUID().uuidString
        try FileManager.default.createDirectory(atPath: made, withIntermediateDirectories: true)
        let real = try XCTUnwrap(realpath(made, nil))
        defer { free(real) }
        root = String(cString: real)
        for folder in ["from", "trash", "outside"] { try makeFolder(folder) }
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(atPath: root)
    }

    private func at(_ relative: String) -> String { root + "/" + relative }

    private func makeFolder(_ relative: String) throws {
        try FileManager.default.createDirectory(atPath: at(relative), withIntermediateDirectories: true)
    }

    private func makeFile(_ relative: String) {
        XCTAssertTrue(FileManager.default.createFile(atPath: at(relative), contents: Data("x".utf8)))
    }

    private func group(_ relative: String) -> gid_t? {
        var info = stat()
        return lstat(at(relative), &info) == 0 ? info.st_gid : nil
    }

    private func otherGroup() throws -> gid_t {
        var groups = [gid_t](repeating: 0, count: 128)
        let count = getgroups(128, &groups)
        let current = group("from")
        return try XCTUnwrap(groups.prefix(Int(max(count, 0))).first { $0 != current })
    }

    private func move(_ relative: String, gid: gid_t) -> RightKitTrashMoveOutcome {
        // No refusal: these folders are outside what the policy allows.
        RightKitTrashMover.move(at(relative), toTrash: at("trash"), uid: getuid(), gid: gid, refusal: { _ in nil })
    }

    func testMovesATreeAndGivesEveryEntryToTheUser() throws {
        try makeFolder("from/App/sub")
        makeFile("from/App/sub/file")
        let gid = try otherGroup()

        XCTAssertEqual(move("from/App", gid: gid), .moved(target: at("trash/App"), unownedEntries: 0))

        for moved in ["trash/App", "trash/App/sub", "trash/App/sub/file"] { XCTAssertEqual(group(moved), gid, moved) }
    }

    func testALinkSwappedIntoThePathIsNotFollowed() throws {
        makeFile("outside/file")
        try FileManager.default.createSymbolicLink(atPath: at("from/sub"), withDestinationPath: at("outside"))

        guard case .failed = move("from/sub/file", gid: getgid()) else { return XCTFail("followed the link") }

        XCTAssertNotNil(group("outside/file"))
        XCTAssertNil(group("trash/file"))
    }

    func testALinkInPlaceOfTheTrashIsNotFollowed() throws {
        makeFile("from/file")
        try FileManager.default.createSymbolicLink(atPath: at("linked"), withDestinationPath: at("outside"))

        let outcome = RightKitTrashMover.move(
            at("from/file"), toTrash: at("linked"), uid: getuid(), gid: getgid(), refusal: { _ in nil })

        guard case .failed = outcome else { return XCTFail("followed the link") }
        XCTAssertNotNil(group("from/file"))
        XCTAssertNil(group("outside/file"))
    }

    func testALinkInsideTheTreeKeepsItsTargetUntouched() throws {
        makeFile("outside/file")
        try makeFolder("from/App")
        try FileManager.default.createSymbolicLink(
            atPath: at("from/App/link"), withDestinationPath: at("outside/file"))
        let gid = try otherGroup()
        let before = group("outside/file")

        XCTAssertEqual(move("from/App", gid: gid), .moved(target: at("trash/App"), unownedEntries: 0))

        XCTAssertEqual(group("trash/App/link"), gid)
        XCTAssertEqual(group("outside/file"), before)
    }

    func testAFileWithASecondHardLinkKeepsItsOwner() throws {
        makeFile("outside/file")
        try makeFolder("from/App")
        XCTAssertEqual(link(at("outside/file"), at("from/App/hard")), 0)
        let gid = try otherGroup()
        let before = group("outside/file")

        XCTAssertEqual(move("from/App", gid: gid), .moved(target: at("trash/App"), unownedEntries: 1))

        XCTAssertEqual(group("outside/file"), before)
        XCTAssertEqual(group("trash/App"), gid)
    }

    /// A name in another case stands for any name that no longer says which folder was opened.
    func testTheRefusalIsAskedAboutTheOpenedFolderNotTheName() throws {
        makeFile("from/file")
        try XCTSkipUnless(FileManager.default.fileExists(atPath: at("FROM/file")), "case-sensitive volume")
        var asked: [String] = []

        let outcome = RightKitTrashMover.move(
            at("FROM/file"), toTrash: at("trash"), uid: getuid(), gid: getgid(),
            refusal: {
                asked.append($0)
                return "no"
            })

        XCTAssertEqual(asked, [at("from/file")])
        XCTAssertEqual(outcome, .failed(code: Int(EPERM), reason: "no"))
        XCTAssertNotNil(group("from/file"))
        XCTAssertNil(group("trash/file"))
    }

    func testTheMoverAppliesThePolicyItself() {
        makeFile("from/file")

        let outcome = RightKitTrashMover.move(at("from/file"), toTrash: at("trash"), uid: getuid(), gid: getgid())

        guard case .failed(let code, _) = outcome else { return XCTFail("moved what the policy refuses") }
        XCTAssertEqual(code, Int(EPERM))
        XCTAssertNotNil(group("from/file"))
    }

    func testATrashThatIsALinkIsNotPrepared() throws {
        try makeFolder("home")
        XCTAssertTrue(RightKitTrashMover.prepareTrash(inHome: at("home"), uid: getuid(), gid: getgid()))
        XCTAssertEqual(rmdir(at("home/.Trash")), 0)
        try FileManager.default.createSymbolicLink(atPath: at("home/.Trash"), withDestinationPath: at("outside"))

        XCTAssertFalse(RightKitTrashMover.prepareTrash(inHome: at("home"), uid: getuid(), gid: getgid()))
    }
}
#endif
