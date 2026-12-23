import Foundation

/// What a source text view has already been given, so host updates and the user's typing do not overwrite
/// each other. The view's coordinator holds it.
public struct SourceViewSync {
    public private(set) var lastContent = ""
    private var lastLanguageKey = ""
    private var lastEditable = false
    private var lastFocusLine: Int?
    private var isApplyingExternalState = false

    public init() {}

    public static func languageKey(_ language: String) -> String {
        language.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    /// Whether the view must be rebuilt from the host's state.
    public func needsApply(
        content: String,
        languageKey: String,
        isEditable: Bool,
        displayedText: @autoclosure () -> String
    ) -> Bool {
        lastLanguageKey != languageKey ||
            lastEditable != isEditable ||
            (content != lastContent && content != displayedText())
    }

    /// Call before writing to the view: edits it reports until `didApply` are not the user's.
    public mutating func willApply() {
        isApplyingExternalState = true
    }

    public mutating func didApply(content: String, languageKey: String, isEditable: Bool) {
        lastContent = content
        lastLanguageKey = languageKey
        lastEditable = isEditable
        lastFocusLine = nil
        isApplyingExternalState = false
    }

    /// The line to scroll to, or nil when the focus has not changed or names no line.
    public mutating func lineToFocus(_ focusLine: Int?) -> Int? {
        guard focusLine != lastFocusLine else { return nil }
        lastFocusLine = focusLine
        guard let focusLine, focusLine > 0 else { return nil }
        return focusLine
    }

    /// Records a change the view reported. False when it is the host's own write or changes nothing.
    public mutating func userEdited(_ text: @autoclosure () -> String) -> Bool {
        guard !isApplyingExternalState else { return false }
        let latestText = text()
        guard latestText != lastContent else { return false }
        lastContent = latestText
        return true
    }
}
