import Foundation

public enum TranscriptPolishMode: String, CaseIterable, Identifiable, Sendable {
    case raw
    case clean
    case command
    case polish

    public var id: String { rawValue }

    /// The mode an advanced-cleanup switch selects.
    public init(advancedCleanup: Bool) {
        self = advancedCleanup ? .polish : .clean
    }
}

/// On-device transcript cleanup: spoken punctuation, filler removal and casing.
public enum TranscriptPolisher {
    public static func apply(_ text: String, mode: TranscriptPolishMode, rules: UserTextRules = .empty) -> String {
        switch mode {
        case .raw:
            return text
        case .clean:
            return punctuate(sentenceCase(applyInlineMacros(UserTextRuleApplier.apply(normalize(text), rules: rules))))
        case .command:
            return applyInlineMacros(UserTextRuleApplier.apply(normalize(text), rules: rules)).lowercased()
        case .polish:
            return punctuate(sentenceCase(polishLocally(applyInlineMacros(UserTextRuleApplier.apply(normalize(text), rules: rules)))))
        }
    }

    private static func normalize(_ text: String) -> String {
        text
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func applyInlineMacros(_ text: String) -> String {
        var out = text
        for replacement in cachedInlineReplacements {
            out = replacement.regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: replacement.template
            )
        }
        for cleanup in cachedInlineCleanups {
            out = cleanup.regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: cleanup.template
            )
        }
        return cachedWhitespaceCollapse
            .regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: cachedWhitespaceCollapse.template
            )
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func polishLocally(_ text: String) -> String {
        capitalizeStandaloneI(
            collapseRepeatedWords(
                stripLaughter(stripFillers(text))
            )
        )
    }

    private static func stripLaughter(_ text: String) -> String {
        let stripped = cachedLaughter.regex.stringByReplacingMatches(
            in: text,
            options: [],
            range: NSRange(text.startIndex..., in: text),
            withTemplate: ""
        )
        return cachedWhitespaceCollapse.regex.stringByReplacingMatches(
            in: stripped,
            options: [],
            range: NSRange(stripped.startIndex..., in: stripped),
            withTemplate: " "
        ).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func stripFillers(_ text: String) -> String {
        var out = text
        for filler in cachedFillerReplacements {
            out = filler.regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: filler.template
            )
        }
        return cachedWhitespaceCollapse
            .regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: cachedWhitespaceCollapse.template
            )
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func collapseRepeatedWords(_ text: String) -> String {
        var out = text
        while true {
            let next = cachedRepeatCollapse.regex.stringByReplacingMatches(
                in: out,
                options: [],
                range: NSRange(out.startIndex..., in: out),
                withTemplate: cachedRepeatCollapse.template
            )
            if next == out { return out }
            out = next
        }
    }

    private static func capitalizeStandaloneI(_ text: String) -> String {
        var out = cachedIContraction.regex.stringByReplacingMatches(
            in: text,
            options: [],
            range: NSRange(text.startIndex..., in: text),
            withTemplate: cachedIContraction.template
        )
        out = cachedIStandalone.regex.stringByReplacingMatches(
            in: out,
            options: [],
            range: NSRange(out.startIndex..., in: out),
            withTemplate: cachedIStandalone.template
        )
        return out
    }

    private static func sentenceCase(_ text: String) -> String {
        guard let first = text.first else { return text }
        return first.uppercased() + String(text.dropFirst())
    }

    private static func punctuate(_ text: String) -> String {
        guard let last = text.last, !".?!".contains(last) else { return text }
        return "\(text)."
    }

    private static let inlineReplacements: [(String, String)] = [
        (#"(?i)\b(?:new[\s-]?paragraph|start a new paragraph)\b"#, "\n\n"),
        (#"(?i)\b(?:new[\s-]?line|newline|next[\s-]?line|line[\s-]?break|skip a line)\b"#, "\n"),
        (#"(?i)\b(?:period|full[\s-]?stop|dot)\b"#, "."),
        (#"(?i)\bcomma\b"#, ","),
        (#"(?i)\bquestion[\s-]?mark\b"#, "?"),
        (#"(?i)\bexclamation[\s-]?(?:mark|point)\b"#, "!"),
        (#"(?i)\bcolon\b"#, ":"),
        (#"(?i)\bsemi[\s-]?colon\b"#, ";"),
        (#"(?i)\b(?:em[\s-]?dash|dash)\b"#, "-"),
        (#"(?i)\bellipsis\b"#, "..."),
        (#"(?i)\b(?:quotation[\s-]?mark|double[\s-]?quote)\b"#, #"""#),
        (#"(?i)\b(?:apostrophe|single[\s-]?quote)\b"#, "'"),
        (#"(?i)\b(?:asterisk|star)\b"#, "*"),
        (#"(?i)\bampersand\b"#, "&"),
        (#"(?i)\b(?:percent[\s-]?sign|per[\s-]?cent|percentage[\s-]?symbol)\b"#, "%"),
        (#"(?i)\b(?:forward[\s-]?slash|slash|divided[\s-]?by)\b"#, "/"),
        (#"(?i)\bback[\s-]?slash\b"#, #"\"#),
        (#"(?i)\bunderscore\b"#, "_"),
        (#"(?i)\b(?:hashtag|number[\s-]?sign|pound[\s-]?sign)\b"#, "#"),
        (#"(?i)\bat[\s-]?(?:sign|symbol|the[\s-]?rate)\b"#, "@"),
        (#"(?i)\b(?:(?:open|opening|left)[\s-]?angle[\s-]?bracket|less[\s-]?than[\s-]?sign)\b"#, "<"),
        (#"(?i)\b(?:(?:close|closing|closed|right)[\s-]?angle[\s-]?bracket|greater[\s-]?than[\s-]?sign)\b"#, ">"),
        (#"(?i)\bplus(?:[\s-]?sign)?\b"#, "+"),
        (#"(?i)\b(?:minus[\s-]?sign|negative[\s-]?sign)\b"#, "-"),
        (#"(?i)\bequals(?:[\s-]?sign)?\b"#, "="),
        (#"(?i)\b(?:open|opening)[\s-]?(?:paren|parenthesis|parentheses)\b"#, "("),
        (#"(?i)\b(?:close|closing|closed)[\s-]?(?:paren|parenthesis|parentheses)\b"#, ")"),
        (#"(?i)\b(?:open|opening)[\s-]?(?:bracket|brackets|square[\s-]?bracket)\b"#, "["),
        (#"(?i)\b(?:close|closing|closed)[\s-]?(?:bracket|brackets|square[\s-]?bracket)\b"#, "]"),
        (#"(?i)\b(?:open|opening)[\s-]?(?:brace|braces|curly[\s-]?brace)\b"#, "{"),
        (#"(?i)\b(?:close|closing|closed)[\s-]?(?:brace|braces|curly[\s-]?brace)\b"#, "}"),
    ]

    private static let inlineCleanups: [(String, String)] = [
        (#"[ \t]*\n[ \t]*"#, "\n"),
        (#"\n[,;:.]\s*"#, "\n"),
        (#"\s+([?!.,:;%\)\]\}])"#, "$1"),
        (#"\.\s+(com|net|org|io|ai|app|dev|co|in|me|xyz|site|online)\b"#, ".$1"),
        (#"#\s+([A-Za-z0-9_])"#, "#$1"),
        (#"<\s+([A-Za-z/])"#, "<$1"),
        (#"\s+([()\[\]{}<>#@&*_~=+/\\-])\s+"#, "$1"),
        (#"\s+([<>#@&*_~=+/\\-])$"#, "$1"),
        (#",\s*([?!.,:;()\[\]{}])\s*,?\s*"#, "$1 "),
        (#"([^\s(\[{])([(\[{])"#, "$1 $2"),
        (#"([)\]}])([A-Za-z0-9])"#, "$1 $2"),
    ]

    private static let fillerReplacements: [(String, String)] = [
        (#"(?i)^\s*(?:(?:so|okay|ok|well)[ \t,.;:!?]+)+"#, ""),
        // Hesitations are NOT removed here. N0 owns them, at the piece level in
        // `ParakeetCoreMLRuntime.stripMandatoryFillers`, so they are gone before
        // this layer AND before any AI polish — which this regex never reached.
        // It also carried a seven-variant list that matched neither the Rust
        // core's nor the measured corpus.
        (#"(?i)(^|[ \t\n,.;:!?]+)(?:you\s+know|i\s+mean)($|[ \t,.;:!?]+)"#, "$1"),
    ]

    private struct CachedReplacement: Sendable {
        let regex: NSRegularExpression
        let template: String

        init(pattern: String, template: String) {
            // The pattern is a static literal in this file, so a failure here is a developer typo
            // and should crash loudly at launch.
            do {
                self.regex = try NSRegularExpression(pattern: pattern, options: [])
            } catch {
                preconditionFailure("invalid built-in polish pattern \(pattern): \(error)")
            }
            self.template = template
        }
    }

    private static let cachedInlineReplacements: [CachedReplacement] = inlineReplacements.map {
        CachedReplacement(pattern: $0.0, template: $0.1)
    }
    private static let cachedInlineCleanups: [CachedReplacement] = inlineCleanups.map {
        CachedReplacement(pattern: $0.0, template: $0.1)
    }
    private static let cachedFillerReplacements: [CachedReplacement] = fillerReplacements.map {
        CachedReplacement(pattern: $0.0, template: $0.1)
    }
    private static let cachedWhitespaceCollapse = CachedReplacement(
        pattern: #"[ \t]+"#,
        template: " "
    )
    private static let cachedRepeatCollapse = CachedReplacement(
        pattern: #"(?i)\b([A-Za-z][A-Za-z']*)\s+\1\b"#,
        template: "$1"
    )
    private static let cachedLaughter = CachedReplacement(
        pattern: #"(?i)(?:\[|\()\s*(?:laughs?|laughter|chuckles?)\s*(?:\]|\))"#,
        template: ""
    )
    private static let cachedIContraction = CachedReplacement(
        pattern: #"(?i)\bi('m|'ve|'ll|'d)\b"#,
        template: "I$1"
    )
    private static let cachedIStandalone = CachedReplacement(
        pattern: #"(?i)\bi\b"#,
        template: "I"
    )
}
