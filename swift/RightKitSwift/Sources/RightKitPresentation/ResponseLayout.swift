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
}

extension Array where Element == InlineRun {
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
