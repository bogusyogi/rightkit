import Foundation

extension DisplayTable {
    /// Whether the table reads as a grid in `width` points, or has to be stacked row by row.
    public func fitsAsGrid(width: Double = 560, maximumColumns: Int = 4) -> Bool {
        let columns = headers.count
        guard columns > 0 else { return false }
        var estimate = 0.0
        for column in 0..<columns {
            var longest = headers[column].count
            for row in rows where column < row.count { longest = max(longest, row[column].count) }
            estimate += Double(min(longest, 28)) * 7.5 + 18
        }
        return columns <= maximumColumns && estimate <= width
    }

    /// The header of a column, or `missing` with the column's number from 1 when the table names none.
    public func header(_ column: Int, missing: (_ number: Int) -> String) -> String {
        column < headers.count && !headers[column].isEmpty ? headers[column] : missing(column + 1)
    }

    public func columns(of row: [String]) -> Int { max(headers.count, row.count) }

    public func cell(_ column: Int, of row: [String]) -> String { column < row.count ? row[column] : "" }
}

extension TextDocument {
    /// Whether the document opens with one short line of text, at most `maximumCharacters` long, before more.
    public func leadsWithParagraph(maximumCharacters: Int) -> Bool {
        guard elements.count > 1, case .paragraph(let runs) = elements[0] else { return false }
        let text = runs.map(\.text).joined()
        return text.count <= maximumCharacters && !text.contains("\n")
    }
}

extension Array where Element == InlineRun {
    /// The runs as one string. A link shows its address after its text unless the text is the address, so the
    /// reader sees where it goes. `code` styles a code run.
    public func attributed(code: (inout AttributedString) -> Void) -> AttributedString {
        var result = AttributedString()
        for run in self {
            var piece = AttributedString(run.text)
            var intent: InlinePresentationIntent = []
            if run.emphasis { intent.insert(.emphasized) }
            if run.strong { intent.insert(.stronglyEmphasized) }
            if run.code {
                intent.insert(.code)
                code(&piece)
            }
            if !intent.isEmpty { piece.inlinePresentationIntent = intent }
            if let link = run.link, link.absoluteString != run.text {
                piece += AttributedString(" (\(link.absoluteString))")
            }
            result += piece
        }
        return result
    }

    /// Splits the leading em spaces that mark a nested list item from its runs.
    public func leadingIndent() -> (depth: Int, runs: [InlineRun]) {
        guard let first, first.text.hasPrefix("\u{2003}") else { return (0, self) }
        let depth = first.text.prefix { $0 == "\u{2003}" }.count
        var rest = self
        rest[0] = InlineRun(String(first.text.dropFirst(depth)), emphasis: first.emphasis,
                            strong: first.strong, code: first.code, link: first.link)
        return (depth, rest)
    }
}
