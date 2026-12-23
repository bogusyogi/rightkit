#if os(macOS)
import XCTest
@testable import RightKitLauncher

@MainActor
final class RightKitNotesTests: XCTestCase {
    func testPinDeleteAndReloadKeepTheStoredForm() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let notes = RightKitNotes(folder: { folder })
        let note = notes.create("Shopping list")
        XCTAssertEqual(try String(contentsOf: folder.appendingPathComponent(note.id), encoding: .utf8), "# Shopping list")
        notes.setPinned(note.id, true)
        let index = folder.appendingPathComponent("notes-index.json")
        XCTAssertEqual(try String(contentsOf: index, encoding: .utf8),
                       "{\"notes\":{\"\(note.id)\":{\"pinned\":true}},\"version\":1}")
        notes.delete(note.id)
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.appendingPathComponent(".trash/" + note.id).path))
        notes.reload()
        XCTAssertEqual(notes.trashed.map(\.title), ["Shopping list"])
        XCTAssertTrue(notes.live.isEmpty)
    }
}
#endif
