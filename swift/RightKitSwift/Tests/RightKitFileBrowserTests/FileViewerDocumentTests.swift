import XCTest

@testable import RightKitFileBrowser

private struct Document: FileViewerDocument {
    var filePath = "/w/notes.md"
    var isLoading = false
    var isSaving = false
    var language = "text"
    var etag = "e1"
    var totalLines = 0
    var content = "a"
    var originalContent = "a"
    var revisions: [CachedFileRevision] = []
    var showDiff = false
    var isEditing = true
    var exitEditingAfterSave = false
    var errorMessage: String?
    var conflict: FileSaveConflict?
}

final class FileViewerDocumentTests: XCTestCase {
    func testSaveAndExitWithoutChangesLeavesEditingAndWritesNothing() {
        var document = Document()
        XCTAssertNil(document.beginSave(andExit: true))
        XCTAssertFalse(document.isEditing)
        XCTAssertFalse(document.isSaving)
    }

    func testStaleSaveOffersOverwriteWithoutAnEtag() {
        var document = Document()
        document.content = "b"
        XCTAssertEqual(document.beginSave(andExit: false)?.expectedEtag, "e1")
        XCTAssertNil(document.beginSave(andExit: false))
        document.saveFailed(.staleRevision(expected: "e1", actual: "e2"))
        XCTAssertEqual(document.conflict?.actualEtag, "e2")
        let overwrite = document.beginOverwrite()
        XCTAssertNotNil(overwrite)
        XCTAssertNil(overwrite?.expectedEtag)
        document.saved(etag: "e3")
        XCTAssertFalse(document.isDirty)
        XCTAssertEqual(document.etag, "e3")
    }

    func testAnEmptiedFileDoesNotFillWithAnOlderRevision() {
        var document = Document()
        document.content = ""
        document.originalContent = ""
        document.etag = "e-empty"
        let older = CachedFileRevision(path: document.filePath, etag: "e-old", content: "old text", fetchedAtMs: 2)
        let empty = CachedFileRevision(path: document.filePath, etag: "e-empty", content: "", fetchedAtMs: 1)
        document.received(revisions: [older, empty])
        XCTAssertEqual(document.content, "")
        XCTAssertEqual(document.etag, "e-empty")
    }

    func testTextTypedWhileASaveRunsStaysUnsavedAndKeepsEditing() {
        var document = Document()
        document.content = "b"
        let request = document.beginSave(andExit: true)
        XCTAssertEqual(request?.content, "b")
        document.content = "bc"
        document.saved(etag: "e2", content: request?.content ?? "")
        XCTAssertEqual(document.originalContent, "b")
        XCTAssertTrue(document.isDirty)
        XCTAssertTrue(document.isEditing)
        XCTAssertEqual(document.etag, "e2")
    }

    func testSimpleDiffMarksRemovedAndInsertedLines() {
        XCTAssertEqual(makeSimpleDiff(oldText: "a\nb", newText: "a\nc"), "  a\n- b\n+ c")
    }
}
