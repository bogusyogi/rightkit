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

    func testTextTypedWhileSavingStaysUnsaved() {
        var document = Document()
        document.content = "b"
        let steps = document.handle(.saveAndExitTapped, rootPath: "/w", keptCache: { $0 })
        guard case let .write(_, request)? = steps.first else { return XCTFail("no write") }
        document.content = "bc"
        let response = FileWriteResponse(
            data: FileWritePayload(path: "/w/notes.md", size: 1, modifiedAt: "", etag: "e2"))
        let after = document.handle(
            .written(.success(response), sent: request.content), rootPath: "/w", keptCache: { $0 })
        XCTAssertEqual(document.originalContent, "b")
        XCTAssertTrue(document.isDirty)
        XCTAssertTrue(document.isEditing)
        guard case let .recordSaved(_, _, recorded)? = after.first else { return XCTFail("not recorded") }
        XCTAssertEqual(recorded, "b")
    }

    func testSimpleDiffMarksRemovedAndInsertedLines() {
        XCTAssertEqual(makeSimpleDiff(oldText: "a\nb", newText: "a\nc"), "  a\n- b\n+ c")
    }
}
