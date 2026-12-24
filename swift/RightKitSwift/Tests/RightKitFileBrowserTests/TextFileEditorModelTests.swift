import Foundation
import XCTest

@testable import RightKitFileBrowser

@MainActor
final class TextFileEditorModelTests: XCTestCase {
    private var folder: URL!
    private var file: URL { folder.appendingPathComponent("notes.txt") }

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data("one".utf8).write(to: file)
    }

    override func tearDown() async throws {
        try FileManager.default.removeItem(at: folder)
    }

    private func text(_ url: URL) throws -> String { try String(contentsOf: url, encoding: .utf8) }

    private func openedEditor() async -> TextFileEditorModel {
        let editor = TextFileEditorModel(fileURL: file, languageService: nil)
        await editor.load()
        return editor
    }

    func testSavesTwiceWhenOnlyTheEditorChangesTheFile() async throws {
        let editor = await openedEditor()
        for next in ["two", "three"] {
            editor.edit(next)
            await editor.save()
            XCTAssertNil(editor.saveError)
            XCTAssertEqual(try text(file), next)
        }
        XCTAssertNil(editor.savedCopyURL)
    }

    func testKeepsBothWhenTheFileChangedMeanwhile() async throws {
        let editor = await openedEditor()
        editor.edit("mine")
        try Data("theirs".utf8).write(to: file)
        await editor.save()

        XCTAssertEqual(try text(file), "theirs")
        let copy = try XCTUnwrap(editor.savedCopyURL)
        XCTAssertEqual(copy.lastPathComponent, "notes (edited copy).txt")
        XCTAssertEqual(try text(copy), "mine")
        XCTAssertNotNil(editor.saveError)

        editor.edit("mine again")
        await editor.save()
        XCTAssertEqual(try text(copy), "mine again")
        XCTAssertEqual(try text(file), "theirs")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.path).count, 2)
    }

    func testAnEarlierCopyIsNotReplaced() async throws {
        let earlier = folder.appendingPathComponent("notes (edited copy).txt")
        try Data("earlier".utf8).write(to: earlier)
        let editor = await openedEditor()
        editor.edit("mine")
        try Data("theirs".utf8).write(to: file)
        await editor.save()

        XCTAssertEqual(try text(earlier), "earlier")
        XCTAssertEqual(editor.savedCopyURL?.lastPathComponent, "notes (edited copy 2).txt")
    }

    func testAFileRemovedMeanwhileIsWrittenAgain() async throws {
        let editor = await openedEditor()
        editor.edit("mine")
        try FileManager.default.removeItem(at: file)
        await editor.save()
        XCTAssertNil(editor.saveError)
        XCTAssertEqual(try text(file), "mine")
    }
}
