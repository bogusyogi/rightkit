import Foundation

public struct TextSnippetRule: Codable, Equatable, Identifiable, Sendable {
    public let id: UUID
    public var trigger: String
    public var replacement: String

    public init(id: UUID = UUID(), trigger: String, replacement: String) {
        self.id = id
        self.trigger = trigger
        self.replacement = replacement
    }
}

public struct UserTextRules: Codable, Equatable, Sendable {
    public var vocabulary: [String] = []
    public var snippets: [TextSnippetRule] = []

    public init(vocabulary: [String] = [], snippets: [TextSnippetRule] = []) {
        self.vocabulary = vocabulary
        self.snippets = snippets
    }

    public static let freeVocabularyCap = 100
    public static let proVocabularyCap = 2_000
    public static let freeSnippetCap = 100
    public static let proSnippetCap = 100

    public static let empty = UserTextRules()

    public var normalized: UserTextRules {
        UserTextRules(
            vocabulary: Self.normalizedVocabulary(vocabulary, cap: Self.freeVocabularyCap),
            snippets: Self.normalizedSnippets(snippets)
        )
    }

    public func normalized(isPro: Bool) -> UserTextRules {
        UserTextRules(
            vocabulary: Self.normalizedVocabulary(vocabulary, cap: isPro ? Self.proVocabularyCap : Self.freeVocabularyCap),
            snippets: Self.normalizedSnippets(snippets, cap: isPro ? Self.proSnippetCap : Self.freeSnippetCap)
        )
    }

    public static func parseCSVLine(_ line: String) -> String? {
        var iter = line.makeIterator()
        var current = ""
        var inQuotes = false
        var hadContent = false
        while let ch = iter.next() {
            if ch == "\"" {
                inQuotes.toggle()
                hadContent = true
                continue
            }
            if ch == "," && !inQuotes {
                break
            }
            current.append(ch)
            hadContent = true
        }
        let trimmed = current.trimmingCharacters(in: .whitespacesAndNewlines)
        return hadContent ? trimmed : nil
    }

    public static func parseVocabularyCSV(_ csv: String) -> [String] {
        var out: [String] = []
        for rawLine in csv.split(whereSeparator: \.isNewline) {
            let line = String(rawLine)
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty || trimmed.hasPrefix("#") { continue }
            if let term = parseCSVLine(line), !term.isEmpty {
                out.append(term)
            }
        }
        return out
    }

    public static func normalizedVocabulary(_ terms: [String], cap: Int = freeVocabularyCap) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        for term in terms {
            let trimmed = term
                .replacingOccurrences(of: "\u{200B}", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let key = trimmed.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            guard !trimmed.isEmpty, !seen.contains(key) else { continue }
            seen.insert(key)
            out.append(trimmed)
        }
        return Array(out.prefix(max(0, cap)))
    }

    public static func normalizedSnippets(_ snippets: [TextSnippetRule], cap: Int = freeSnippetCap) -> [TextSnippetRule] {
        var seen: Set<String> = []
        var out: [TextSnippetRule] = []
        for snippet in snippets {
            let trigger = snippet.trigger
                .replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\u{200B}", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let replacement = snippet.replacement
                .replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\u{200B}", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let key = trigger.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            guard !trigger.isEmpty, !replacement.isEmpty, !seen.contains(key) else { continue }
            seen.insert(key)
            out.append(TextSnippetRule(id: snippet.id, trigger: trigger, replacement: replacement))
        }
        return Array(out.prefix(max(0, cap)))
    }
}

/// Persists `UserTextRules` as JSON under one key of the host's (usually App Group) defaults.
public struct UserTextRulesStore: @unchecked Sendable {
    private let key: String
    private let defaults: UserDefaults?

    public init(defaults: UserDefaults?, key: String = "userTextRules") {
        self.defaults = defaults
        self.key = key
    }

    /// Every saved rule. The free cap limits what can be added, never what was already saved.
    public func load() -> UserTextRules {
        guard let data = defaults?.data(forKey: key),
              let rules = try? JSONDecoder().decode(UserTextRules.self, from: data) else {
            return .empty
        }
        return rules.normalized(isPro: true)
    }

    public func save(_ rules: UserTextRules) {
        if let data = try? JSONEncoder().encode(rules.normalized) {
            defaults?.set(data, forKey: key)
        }
    }

    public func save(_ rules: UserTextRules, isPro: Bool) {
        write(rules.normalized(isPro: isPro))
    }

    func write(_ rules: UserTextRules) {
        if let data = try? JSONEncoder().encode(rules) {
            defaults?.set(data, forKey: key)
        }
    }

    public func clear() {
        defaults?.removeObject(forKey: key)
    }
}

public enum UserTextRuleApplier {
    public static func apply(_ text: String, rules: UserTextRules) -> String {
        guard !rules.snippets.isEmpty || !rules.vocabulary.isEmpty else { return text }
        return applyVocabularyCasing(applySnippets(text, snippets: rules.snippets), vocabulary: rules.vocabulary)
    }

    public static func applySnippets(_ text: String, snippets: [TextSnippetRule]) -> String {
        var out = text
        for snippet in snippets {
            out = out.replacingOccurrences(
                of: wordPattern(for: snippet.trigger),
                with: escapedReplacement(snippet.replacement),
                options: .regularExpression
            )
        }
        return normalizeSpaces(out)
    }

    public static func applyVocabularyCasing(_ text: String, vocabulary: [String]) -> String {
        var out = text
        let spoken = Set(words(in: text))
        for term in vocabulary {
            // A search per term is slow for a long list, so a term whose first word was not said is skipped.
            if let first = words(in: term).first, !spoken.contains(first) { continue }
            out = out.replacingOccurrences(
                of: wordPattern(for: term),
                with: escapedReplacement(term),
                options: [.regularExpression, .caseInsensitive]
            )
        }
        return out
    }

    private static func words(in text: String) -> [String] {
        text.lowercased()
            .split { !($0.isLetter || $0.isNumber || $0 == "_") }
            .map(String.init)
    }

    private static func wordPattern(for literal: String) -> String {
        #"(?i)(?<![\p{L}\p{N}_])"# + NSRegularExpression.escapedPattern(for: literal) + #"(?![\p{L}\p{N}_])"#
    }

    private static func escapedReplacement(_ replacement: String) -> String {
        NSRegularExpression.escapedTemplate(for: replacement)
    }

    private static func normalizeSpaces(_ text: String) -> String {
        text
            .replacingOccurrences(of: #"[ \t]+"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"[ \t]*\n[ \t]*"#, with: "\n", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
