import Foundation

/// What a highlighted span of source is; the host picks its colour.
public enum CodeToken: Sendable {
    case keyword
    case string
    case number
    case comment
    case command
}

/// Regex highlighting rules per fence language.
public enum CodeHighlighting {
    /// Spans in the order to paint them: a later span covers an earlier one.
    public static func spans(in code: String, language: String?) -> [(range: Range<String.Index>, token: CodeToken)] {
        guard !code.isEmpty else { return [] }
        var spans: [(range: Range<String.Index>, token: CodeToken)] = []
        for rule in highlightRules(for: normalizedLanguage(language)) {
            guard let regex = try? NSRegularExpression(pattern: rule.pattern, options: rule.options) else { continue }
            let range = NSRange(code.startIndex..., in: code)
            for match in regex.matches(in: code, options: [], range: range) {
                let groupRange = match.range(at: rule.captureGroup)
                guard groupRange.location != NSNotFound, let sourceRange = Range(groupRange, in: code) else {
                    continue
                }
                spans.append((sourceRange, rule.token))
            }
        }
        return spans
    }

    private struct HighlightRule {
        let pattern: String
        let options: NSRegularExpression.Options
        let captureGroup: Int
        let token: CodeToken

        static func whole(_ pattern: String, token: CodeToken) -> HighlightRule {
            HighlightRule(pattern: pattern, options: [], captureGroup: 0, token: token)
        }
    }

    private static func highlightRules(for language: String?) -> [HighlightRule] {
        var rules: [HighlightRule] = []

        let stringRule = HighlightRule.whole(#""(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'"#, token: .string)
        let numberRule = HighlightRule.whole(#"\b\d+(?:\.\d+)?\b"#, token: .number)
        let hashCommentRule = HighlightRule.whole(#"(?m)#.*$"#, token: .comment)
        let slashCommentRule = HighlightRule.whole(#"//.*|/\*[\s\S]*?\*/"#, token: .comment)
        let sqlCommentRule = HighlightRule.whole(#"(?m)--.*$"#, token: .comment)

        if language == "json" {
            return [
                .whole(#"\b(?:true|false|null)\b"#, token: .keyword),
                numberRule,
                stringRule,
                .whole(#""(?:\\.|[^"\\])*"(?=\s*:)"#, token: .keyword)
            ]
        }

        if let shellRule = shellCommandRule(token: .command), isShellLanguage(language) {
            rules.append(shellRule)
        }

        if let keywordRule = keywordRule(for: language, token: .keyword) {
            rules.append(keywordRule)
        }

        rules.append(stringRule)
        rules.append(numberRule)

        if isSQLLanguage(language) {
            rules.append(sqlCommentRule)
        } else if isHashCommentLanguage(language) {
            rules.append(hashCommentRule)
        } else {
            rules.append(slashCommentRule)
            rules.append(hashCommentRule)
        }

        return rules
    }

    private static func keywordRule(for language: String?, token: CodeToken) -> HighlightRule? {
        let keywords: [String]
        switch language {
        case "swift":
            keywords = [
                "import", "class", "struct", "enum", "protocol", "extension", "func", "let", "var",
                "if", "else", "switch", "case", "default", "for", "while", "repeat", "guard",
                "return", "throw", "throws", "try", "catch", "async", "await", "actor",
                "in", "where", "defer", "do", "public", "private", "internal", "open", "final"
            ]
        case "bash", "sh", "zsh", "shell":
            keywords = [
                "if", "then", "else", "fi", "for", "in", "do", "done", "case", "esac",
                "while", "until", "function", "export", "local", "readonly", "source"
            ]
        case "python", "py":
            keywords = [
                "def", "class", "if", "elif", "else", "for", "while", "in", "return", "import",
                "from", "as", "try", "except", "finally", "with", "lambda", "yield", "async", "await"
            ]
        case "javascript", "js", "typescript", "ts":
            keywords = [
                "function", "const", "let", "var", "if", "else", "switch", "case", "default", "for",
                "while", "return", "class", "extends", "new", "import", "export", "from", "async", "await"
            ]
        case "yaml", "yml":
            return HighlightRule(
                pattern: #"(?m)^\s*([A-Za-z0-9_.-]+):"#,
                options: [],
                captureGroup: 1,
                token: token
            )
        case "sql":
            keywords = [
                "select", "from", "where", "join", "left", "right", "inner", "outer", "group", "by",
                "order", "insert", "into", "values", "update", "set", "delete", "create", "table",
                "alter", "drop", "limit", "offset"
            ]
        default:
            keywords = []
        }

        guard !keywords.isEmpty else { return nil }
        let escaped = keywords.map(NSRegularExpression.escapedPattern(for:))
        let pattern = #"\b("# + escaped.joined(separator: "|") + #")\b"#
        let options: NSRegularExpression.Options = (language == "sql") ? [.caseInsensitive] : []

        return HighlightRule(
            pattern: pattern,
            options: options,
            captureGroup: 0,
            token: token
        )
    }

    private static func shellCommandRule(token: CodeToken) -> HighlightRule? {
        HighlightRule(
            pattern: #"(?m)^\s*(?:\$\s*)?([A-Za-z_][A-Za-z0-9_./-]*)"#,
            options: [],
            captureGroup: 1,
            token: token
        )
    }

    private static func normalizedLanguage(_ language: String?) -> String? {
        guard let raw = language?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
            return nil
        }
        guard let first = raw.split(whereSeparator: \.isWhitespace).first else { return nil }
        return first.lowercased()
    }

    private static func isShellLanguage(_ language: String?) -> Bool {
        guard let language else { return false }
        return ["bash", "sh", "zsh", "shell", "console"].contains(language)
    }

    private static func isSQLLanguage(_ language: String?) -> Bool {
        language == "sql"
    }

    private static func isHashCommentLanguage(_ language: String?) -> Bool {
        guard let language else { return false }
        return ["bash", "sh", "zsh", "shell", "python", "py", "yaml", "yml", "ruby", "rb"].contains(language)
    }
}
