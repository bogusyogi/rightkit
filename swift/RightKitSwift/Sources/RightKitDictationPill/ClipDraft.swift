#if os(macOS)
import Foundation

/// The editable text of the single clipboard card, with the switch between the polished transcript
/// and the raw one.
public struct RightKitPillClipDraft: Equatable, Sendable {
    public var text: String

    public init(text: String = "") { self.text = text }

    /// Call when the card appears and when its delivery changes: unsaved edits are dropped.
    public mutating func reset(to item: RightKitPillClipboardItem?) { text = item?.transcript ?? "" }

    /// True when the item has a raw transcript that differs by more than surrounding whitespace.
    public static func canTogglePolish(_ item: RightKitPillClipboardItem) -> Bool {
        guard let raw = item.rawTranscript else { return false }
        return raw.trimmingCharacters(in: .whitespacesAndNewlines)
            != item.transcript.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func showsRaw(of item: RightKitPillClipboardItem) -> Bool { text == item.rawTranscript }

    /// A card width estimated from the text length, held between `minimum` and `maximum`.
    public func cardWidth(minimum: CGFloat, maximum: CGFloat, perCharacter: CGFloat, padding: CGFloat) -> CGFloat {
        min(maximum, max(minimum, CGFloat(text.count) * perCharacter + padding))
    }

    /// Raw shows: go back to the polished text. Anything else: show the raw text.
    public mutating func togglePolish(_ item: RightKitPillClipboardItem) {
        guard let raw = item.rawTranscript else { return }
        text = text == raw ? item.transcript : raw
    }
}
#endif
