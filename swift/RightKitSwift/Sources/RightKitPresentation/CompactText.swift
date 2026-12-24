import Foundation

public enum CompactText {
    public static func excerpt(_ text: String, limit: Int) -> String {
        guard limit > 0 else { return "" }
        let unified = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let lines = unified.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var out: [String] = []
        var length = 0
        var fence: (char: Character, length: Int)?
        var i = 0
        while i < lines.count {
            let line = lines[i]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            i += 1
            if let open = fence {
                if trimmed.count >= open.length, trimmed.allSatisfy({ $0 == open.char }) { fence = nil; continue }
                guard !trimmed.isEmpty else { continue }
                append(String(line.reversed().drop(while: { $0 == " " || $0 == "\t" }).reversed()), &out, &length, limit)
            } else if let first = trimmed.first, first == "`" || first == "~",
                      let ticks = Optional(trimmed.prefix { $0 == first }.count), ticks >= 3,
                      !(first == "`" && trimmed.dropFirst(ticks).contains("`")) {
                fence = (first, ticks)
                continue
            } else if trimmed.isEmpty || isRule(trimmed) || isTableSeparator(trimmed) {
                continue
            } else {
                append(display(trimmed), &out, &length, limit)
            }
            if length > limit { break }
        }
        return clip(out.joined(separator: "\n"), limit)
    }

    private static func append(_ line: String, _ out: inout [String], _ length: inout Int, _ limit: Int) {
        guard !line.isEmpty else { return }
        out.append(line)
        length += line.count + (out.count > 1 ? 1 : 0)
    }

    private static func display(_ line: String) -> String {
        var text = Substring(line)
        let hashes = text.prefix { $0 == "#" }.count
        if (1...6).contains(hashes), text.dropFirst(hashes).first == " " {
            text = text.dropFirst(hashes)
            while text.first == " " { text = text.dropFirst() }
        }
        while text.first == ">" {
            text = text.dropFirst()
            if text.first == " " { text = text.dropFirst() }
        }
        var prefix = ""
        if let first = text.first, "-*+".contains(first), text.dropFirst().first == " " {
            text = text.dropFirst(2)
            prefix = "\u{2022} "
        }
        var body = String(text)
        if body.hasPrefix("|"), body.hasSuffix("|"), body.count > 1 {
            body = String(body.dropFirst().dropLast())
                .split(separator: "|", omittingEmptySubsequences: false)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .joined(separator: " \u{00B7} ")
        }
        return prefix + InlineParser.plain(body).trimmingCharacters(in: .whitespaces)
    }

    private static func isRule(_ line: String) -> Bool {
        let marks = line.filter { $0 != " " }
        guard marks.count >= 3, let first = marks.first, "-*_=".contains(first) else { return false }
        return marks.allSatisfy { $0 == first }
    }

    private static func isTableSeparator(_ line: String) -> Bool {
        guard line.contains("-"), line.contains("|") else { return false }
        return line.allSatisfy { "|-: ".contains($0) }
    }

    private static func clip(_ text: String, _ limit: Int) -> String {
        guard text.count > limit else { return text }
        let head = Array(text.prefix(limit - 1))
        var end = head.count
        let floor = head.count * 3 / 5
        while end > floor, !head[end - 1].isWhitespace, !head[end - 1].isNewline { end -= 1 }
        if end <= floor { end = head.count }
        var cut = String(head.prefix(end))
        while let last = cut.last, last.isWhitespace || last.isNewline { cut.removeLast() }
        return cut + "\u{2026}"
    }
}

extension CompactText {
    /// What a card shows of `text`: its excerpt, or the raw text when the excerpt is empty, cut to
    /// `limit`, or to `full` once expanded; and whether there is more than `limit` to expand to.
    public static func preview(_ text: String, limit: Int, full: Int, expanded: Bool) -> (body: String, canExpand: Bool) {
        let whole = excerpt(text, limit: Int.max)
        let raw = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let shown = expanded ? full : limit
        let body = excerpt(text, limit: shown)
        return (body.isEmpty ? String(raw.prefix(shown)) : body, (whole.isEmpty ? raw : whole).count > limit)
    }

    /// The first line, cut at a word boundary when longer than `limit`.
    public static func headline(_ text: String, limit: Int) -> String {
        let line = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? text
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count > limit else { return trimmed }
        let cut = String(trimmed.prefix(limit))
        let word = cut.lastIndex(of: " ").map { String(cut[..<$0]) } ?? cut
        return word + "…"
    }

    /// All lines joined by spaces, cut to `limit` characters.
    public static func oneLine(_ text: String, limit: Int) -> String {
        let line = text.split(whereSeparator: \.isNewline).joined(separator: " ")
        return line.count > limit ? String(line.prefix(limit)) + "…" : line
    }
}

extension CompactText {
    /// The start and the end of the text around an ellipsis, `limit` characters in all.
    public static func middle(_ text: String, limit: Int) -> String {
        if text.count <= limit { return text }
        return "\(text.prefix(limit / 2))…\(text.suffix((limit - 1) / 2))"
    }

    /// The text with a capital first letter, and the rest in lower case when asked for.
    public static func capitalized(_ text: String, lowercasingRest: Bool = false) -> String {
        let rest = String(text.dropFirst())
        return text.prefix(1).uppercased() + (lowercasingRest ? rest.lowercased() : rest)
    }
}
