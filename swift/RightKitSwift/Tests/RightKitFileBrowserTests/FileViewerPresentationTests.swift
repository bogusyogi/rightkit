import Testing
@testable import RightKitFileBrowser

private struct Shown: FileViewerDocument {
    var filePath = "notes.md"
    var isLoading = false
    var isSaving = false
    var language = "markdown"
    var etag = ""
    var totalLines = 0
    var content = ""
    var originalContent = ""
    var revisions: [CachedFileRevision] = []
    var showDiff = false
    var isEditing = false
    var exitEditingAfterSave = false
    var errorMessage: String?
    var conflict: FileSaveConflict?
}

@Test func theDiffWinsThenTheEditorThenTheRenderedPageUnlessALineWasAsked() {
    var document = Shown()
    #expect(document.presentation(focusLine: nil) == .markdown)
    #expect(document.presentation(focusLine: 3) == .source)
    document.isEditing = true
    #expect(document.presentation(focusLine: nil) == .editor)
    document.showDiff = true
    #expect(document.presentation(focusLine: nil) == .diff)
    #expect(Shown(filePath: "a.swift", language: "swift").presentation(focusLine: nil) == .source)
}
