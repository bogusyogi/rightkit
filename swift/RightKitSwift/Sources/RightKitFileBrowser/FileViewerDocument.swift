import Foundation

/// A save refused because the file changed on disk since it was read.
public struct FileSaveConflict: Equatable {
    public let expectedEtag: String
    public let actualEtag: String
    public let localContent: String

    public init(expectedEtag: String, actualEtag: String, localContent: String) {
        self.expectedEtag = expectedEtag
        self.actualEtag = actualEtag
        self.localContent = localContent
    }
}

/// One open file: load, edit, save, conflict and revision rules. The host's state type holds the fields.
public protocol FileViewerDocument {
    var filePath: String { get }
    var isLoading: Bool { get set }
    var isSaving: Bool { get set }
    var language: String { get set }
    var etag: String { get set }
    var totalLines: Int { get set }
    var content: String { get set }
    var originalContent: String { get set }
    var revisions: [CachedFileRevision] { get set }
    var showDiff: Bool { get set }
    var isEditing: Bool { get set }
    var exitEditingAfterSave: Bool { get set }
    var errorMessage: String? { get set }
    var conflict: FileSaveConflict? { get set }
}

extension FileViewerDocument {
    public var isDirty: Bool {
        content != originalContent
    }

    public var isMarkdownDocument: Bool {
        let normalizedLanguage = language
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        if normalizedLanguage == "markdown" || normalizedLanguage == "md" || normalizedLanguage == "mdx" {
            return true
        }
        let ext = URL(fileURLWithPath: filePath).pathExtension.lowercased()
        return ext == "md" || ext == "markdown" || ext == "mdx"
    }

    /// The folder that holds the open file.
    public var containingDirectory: String {
        URL(fileURLWithPath: filePath).deletingLastPathComponent().path
    }

    public var diffPreview: String {
        makeSimpleDiff(oldText: originalContent, newText: content)
    }

    public mutating func beginRefresh() {
        isLoading = true
        errorMessage = nil
    }

    public mutating func showCached(_ payload: FileContentPayload) {
        language = payload.language
        totalLines = payload.totalLines
        if isDirty {
            // Unsaved text stays, with the version it was typed on, so saving over a changed file is still refused.
            guard etag.isEmpty else { return }
            // Typed before any version arrived: the file becomes that version and the person chooses.
            conflict = FileSaveConflict(expectedEtag: etag, actualEtag: payload.etag, localContent: content)
        } else {
            content = payload.fullText
        }
        etag = payload.etag
        originalContent = payload.fullText
    }

    public mutating func loaded(_ payload: FileContentPayload) {
        isLoading = false
        showCached(payload)
        errorMessage = nil
        if !isDirty {
            conflict = nil
        }
    }

    /// - Parameter keptCache: words the error when cached content stays on screen.
    public mutating func loadFailed(
        _ error: FilePreviewError,
        keptCache: (String) -> String = { "Refresh failed, showing the cached copy: \($0)" }
    ) {
        isLoading = false
        if content.isEmpty {
            errorMessage = error.localizedDescription
        } else {
            errorMessage = keptCache(error.localizedDescription)
        }
    }

    public mutating func received(revisions newRevisions: [CachedFileRevision]) {
        revisions = newRevisions
        // Only before any load has succeeded: an emptied file has an etag, so an old revision stays out.
        if etag.isEmpty, content.isEmpty, let revision = newRevisions.first {
            content = revision.content
            originalContent = revision.content
            etag = revision.etag
        }
    }

    public mutating func revisionsFailed(_ error: FilePreviewError) {
        if content.isEmpty {
            errorMessage = error.localizedDescription
        }
    }

    /// The write to perform, or nil when a save is running or there is nothing to save before leaving.
    public mutating func beginSave(andExit: Bool) -> FileWriteRequest? {
        guard !isSaving else { return nil }
        if andExit, !isDirty {
            isEditing = false
            return nil
        }
        isSaving = true
        exitEditingAfterSave = andExit
        errorMessage = nil
        return FileWriteRequest(path: filePath, content: content, expectedEtag: etag)
    }

    public mutating func beginOverwrite() -> FileWriteRequest? {
        guard conflict != nil, !isSaving else { return nil }
        conflict = nil
        isSaving = true
        errorMessage = nil
        return FileWriteRequest(path: filePath, content: content, expectedEtag: nil)
    }

    /// Marks everything in `content` as saved, so text typed during the write is lost on close.
    /// Use `saved(etag:content:)` with the text that was sent.
    @available(*, deprecated, message: "Pass the sent text: saved(etag:content:), or .writtenContent in the flow.")
    public mutating func saved(etag newEtag: String) {
        isSaving = false
        etag = newEtag
        originalContent = content
        if exitEditingAfterSave {
            isEditing = false
            showDiff = false
        }
        exitEditingAfterSave = false
        errorMessage = nil
        conflict = nil
    }

    /// Use this when the written text is known: text typed while the write ran stays unsaved and keeps editing open.
    public mutating func saved(etag newEtag: String, content savedContent: String) {
        isSaving = false
        etag = newEtag
        originalContent = savedContent
        if exitEditingAfterSave, content == savedContent {
            isEditing = false
            showDiff = false
        }
        exitEditingAfterSave = false
        errorMessage = nil
        conflict = nil
    }

    public mutating func saveFailed(_ error: FilePreviewError) {
        isSaving = false
        exitEditingAfterSave = false
        if case let .staleRevision(expected, actual) = error {
            errorMessage = nil
            conflict = FileSaveConflict(expectedEtag: expected, actualEtag: actual, localContent: content)
        } else {
            conflict = nil
            errorMessage = error.localizedDescription
        }
    }

    public mutating func discardForReload() {
        conflict = nil
        content = originalContent
    }

    public mutating func cancelEditing() {
        content = originalContent
        isEditing = false
        showDiff = false
        exitEditingAfterSave = false
    }

    public mutating func setEditing(_ editing: Bool) {
        isEditing = editing
        if editing {
            showDiff = false
        }
    }

    public mutating func setShowDiff(_ show: Bool) {
        showDiff = show
        if show {
            isEditing = false
        }
    }

    public mutating func restore(_ revision: CachedFileRevision) {
        content = revision.content
        showDiff = false
    }
}

extension FileViewerDocument {
    public var hasUnsavedEdits: Bool { isEditing && isDirty }

    /// Markdown reads as a rendered page unless a line was asked for.
    public func showsMarkdownPreview(focusLine: Int?) -> Bool { isMarkdownDocument && focusLine == nil }
}
