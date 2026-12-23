#if os(macOS)
import AppKit

@MainActor
public final class RightKitTextInputCapture: NSView, @preconcurrency NSTextInputClient {
    public var onCommit: ((String) -> Void)?
    public var onComposition: ((String) -> Void)?
    public var anchor: () -> NSRect = { .zero }

    private var marked = ""
    private var composing = false

    public override var acceptsFirstResponder: Bool { true }

    public override func keyDown(with event: NSEvent) {
        interpretKeyEvents([event])
    }

    public override func doCommand(by selector: Selector) {}

    public func insertText(_ string: Any, replacementRange: NSRange) {
        let text = Self.plain(string)
        endComposition()
        if !text.isEmpty { onCommit?(text) }
    }

    public func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        marked = Self.plain(string)
        guard !marked.isEmpty else { endComposition(); return }
        composing = true
        onComposition?(marked)
    }

    public func unmarkText() {
        let text = marked
        endComposition()
        if !text.isEmpty { onCommit?(text) }
    }

    public func selectedRange() -> NSRange { NSRange(location: 0, length: 0) }

    public func markedRange() -> NSRange {
        composing ? NSRange(location: 0, length: marked.utf16.count) : NSRange(location: NSNotFound, length: 0)
    }

    public func hasMarkedText() -> Bool { composing }

    public func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? {
        nil
    }

    public func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

    public func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        anchor()
    }

    public func characterIndex(for point: NSPoint) -> Int { NSNotFound }

    private func endComposition() {
        marked = ""
        composing = false
        onComposition?("")
    }

    private static func plain(_ string: Any) -> String {
        if let attributed = string as? NSAttributedString { return attributed.string }
        return string as? String ?? ""
    }
}
#endif
