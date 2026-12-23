import Foundation
import SwiftUI

/// A chat message's markdown as attributed text: fenced code, bullets, headings and inline marks.
public enum ChatMarkdown {
    public static func render(_ text: String, codeFont: Font) -> AttributedString {
        let raw = text.components(separatedBy: "\n")
        var output = AttributedString()
        var prose: [String] = []
        var index = 0
        func flushProse() {
            guard !prose.isEmpty else { return }
            output += inline(prose.joined(separator: "\n"))
            prose.removeAll()
        }
        func newline() { output += AttributedString("\n") }
        while index < raw.count {
            let line = raw[index]
            if let fence = openingFence(line) {
                flushProse()
                if !output.characters.isEmpty { newline() }
                let close = raw[(index + 1)...].firstIndex(where: { closes($0, fence) })
                let end = close ?? raw.count
                var code = AttributedString(raw[(index + 1)..<end].joined(separator: "\n"))
                code.font = codeFont
                output += code
                index = close.map { $0 + 1 } ?? raw.count
                if index < raw.count { newline() }
                continue
            }
            prose.append(line)
            index += 1
        }
        flushProse()
        return output
    }

    private static func openingFence(_ line: String) -> (char: Character, count: Int)? {
        let body = line.drop(while: { $0 == " " })
        guard line.count - body.count <= 3, let first = body.first, first == "`" || first == "~" else { return nil }
        let count = body.prefix(while: { $0 == first }).count
        guard count >= 3 else { return nil }
        if first == "`", body.dropFirst(count).contains("`") { return nil }
        return (first, count)
    }

    private static func closes(_ line: String, _ fence: (char: Character, count: Int)) -> Bool {
        let body = line.drop(while: { $0 == " " })
        guard line.count - body.count <= 3 else { return false }
        let run = body.prefix(while: { $0 == fence.char }).count
        return run >= fence.count && body.dropFirst(run).allSatisfy { $0 == " " }
    }

    private static func inline(_ text: String) -> AttributedString {
        var lines: [String] = []
        for raw in text.components(separatedBy: "\n") {
            let trimmed = raw.drop(while: { $0 == " " })
            let indent = String(raw.prefix(raw.count - trimmed.count))
            if let rest = bulletRest(trimmed) {
                lines.append(indent + "\u{2022} " + rest)
            } else if let rest = headingRest(trimmed) {
                lines.append("**" + rest + "**")
            } else {
                lines.append(raw)
            }
        }
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
        return (try? AttributedString(markdown: lines.joined(separator: "\n"), options: options)) ?? AttributedString(text)
    }

    private static func bulletRest(_ line: Substring) -> String? {
        guard let first = line.first, "-*+".contains(first), line.dropFirst().first == " " else { return nil }
        return String(line.dropFirst(2))
    }

    private static func headingRest(_ line: Substring) -> String? {
        let hashes = line.prefix(while: { $0 == "#" })
        guard (1...6).contains(hashes.count), line.dropFirst(hashes.count).first == " " else { return nil }
        let rest = line.dropFirst(hashes.count + 1).trimmingCharacters(in: .whitespaces)
        return rest.isEmpty ? nil : rest
    }
}
