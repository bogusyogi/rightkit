/// Text that arrives from outside, held to a length before it is laid out. A limit counts Unicode
/// scalars; text of at most that many bytes is never cut.
public enum BoundedText {
    public static func bound(_ text: String, _ limit: Int) -> String {
        guard exceeds(text, limit) else { return text }
        return String(String.UnicodeScalarView(text.unicodeScalars.prefix(limit))) + "…"
    }

    public static func exceeds(_ text: String, _ limit: Int) -> Bool {
        let scalars = text.unicodeScalars
        return text.utf8.count > limit
            && scalars.index(scalars.startIndex, offsetBy: limit, limitedBy: scalars.endIndex)
                .map { $0 < scalars.endIndex } ?? false
    }

    /// The first line that holds anything, held to `limit`. No more than four times `limit` scalars
    /// are read.
    public static func firstLine(_ text: String, _ limit: Int) -> String {
        let head = String(String.UnicodeScalarView(text.unicodeScalars.prefix(limit * 4)))
        let line = head.split(maxSplits: 1, omittingEmptySubsequences: true, whereSeparator: \.isNewline).first
            .map(String.init) ?? ""
        return bound(line, limit)
    }
}
