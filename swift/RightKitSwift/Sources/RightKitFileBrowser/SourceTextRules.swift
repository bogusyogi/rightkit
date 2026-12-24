import Foundation

/// The grammar a source viewer should use for a language name or file-type alias.
public enum SourceGrammar: Equatable, Sendable {
    case swift, javaScript, jsx, typeScript, tsx, json, yaml, toml, markdown, bash, python, css, html

    public init?(language: String) {
        switch language.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "swift": self = .swift
        case "javascript", "js", "mjs", "cjs": self = .javaScript
        case "jsx": self = .jsx
        case "typescript", "ts": self = .typeScript
        case "tsx": self = .tsx
        case "json": self = .json
        case "yaml", "yml": self = .yaml
        case "toml": self = .toml
        case "markdown", "md": self = .markdown
        case "bash", "shell", "sh", "zsh": self = .bash
        case "python", "py": self = .python
        case "css", "scss": self = .css
        case "html", "htm": self = .html
        default: return nil
        }
    }
}

public enum SourceLines {
    /// Lines split on LF only. A CR stays at the end of its line, so joining the lines gives back the file bytes.
    static func lines(_ text: String) -> [String] {
        text.unicodeScalars.split(separator: "\n", omittingEmptySubsequences: false)
            .map { String(String.UnicodeScalarView($0)) }
    }

    /// The UTF-16 offset where a 1-based line starts, the unit text views use for a location; the end of the text for a line past it.
    public static func offset(ofLine line: Int, in content: String) -> Int {
        guard line > 1 else { return 0 }
        var offset = content.startIndex
        var currentLine = 1
        while offset < content.endIndex {
            if currentLine >= line {
                return content.utf16.distance(from: content.startIndex, to: offset)
            }
            if content[offset] == "\n" || content[offset] == "\r\n" {
                currentLine += 1
            }
            content.formIndex(after: &offset)
        }
        return content.utf16.count
    }
}
