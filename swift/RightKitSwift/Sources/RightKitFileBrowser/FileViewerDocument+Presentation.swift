/// Which view an open file shows.
public enum FileViewerPresentation: Equatable, Sendable {
    case diff
    case editor
    case markdown
    case source
}

extension FileViewerDocument {
    /// The diff wins over editing, editing over reading; Markdown renders as a page unless a line was asked for.
    public func presentation(focusLine: Int?) -> FileViewerPresentation {
        if showDiff { return .diff }
        if isEditing { return .editor }
        return isMarkdownDocument && focusLine == nil ? .markdown : .source
    }
}
