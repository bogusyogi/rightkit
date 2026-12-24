import Foundation

/// Line counts for text laid out in a box of a set width.
public enum WrappedLines {
    /// The lines `text` takes: none for no text, else at least one and at most `limit`. `height` measures
    /// the text after it is bounded to what `limit` lines could hold.
    public static func count(_ text: String, limit: Int, lineHeight: CGFloat,
                             height: (String) -> CGFloat) -> Int {
        guard !text.isEmpty else { return 0 }
        let measured = height(BoundedText.bound(text, max(limit, 1) * 80))
        let count = Int(((measured - 0.5) / lineHeight).rounded(.up))
        return min(limit, max(1, count))
    }
}
