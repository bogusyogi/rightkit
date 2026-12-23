import Foundation

/// Markdown constructs a native renderer does not draw.
public enum UnsupportedMarkdownFeature: String, CaseIterable, Sendable {
    case htmlBlock
    case latexMath
}

public struct MessageSemanticSnapshot: Equatable, Sendable {
    public var hasHeading: Bool
    public var hasList: Bool
    public var hasBlockQuote: Bool
    public var hasCodeBlock: Bool
    public var hasInlineCode: Bool
    public var hasTable: Bool
    public var hasTaskList: Bool
    public var links: [String]
    public var pathHints: [String]
    public var commandHints: [String]
    public var unsupportedFeatures: Set<UnsupportedMarkdownFeature>

    public init(
        hasHeading: Bool = false,
        hasList: Bool = false,
        hasBlockQuote: Bool = false,
        hasCodeBlock: Bool = false,
        hasInlineCode: Bool = false,
        hasTable: Bool = false,
        hasTaskList: Bool = false,
        links: [String] = [],
        pathHints: [String] = [],
        commandHints: [String] = [],
        unsupportedFeatures: Set<UnsupportedMarkdownFeature> = []
    ) {
        self.hasHeading = hasHeading
        self.hasList = hasList
        self.hasBlockQuote = hasBlockQuote
        self.hasCodeBlock = hasCodeBlock
        self.hasInlineCode = hasInlineCode
        self.hasTable = hasTable
        self.hasTaskList = hasTaskList
        self.links = links
        self.pathHints = pathHints
        self.commandHints = commandHints
        self.unsupportedFeatures = unsupportedFeatures
    }
}

public struct MessageSemanticExtractor: Sendable {
    public static let live = MessageSemanticExtractor()

    private let shellLanguages: Set<String> = ["bash", "zsh", "sh", "shell", "console"]

    public init() {}

    public func extract(from raw: String) -> MessageSemanticSnapshot {
        guard !raw.isEmpty else { return MessageSemanticSnapshot() }

        let lines = raw.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var snapshot = MessageSemanticSnapshot()
        var commandHints = Set<String>()

        var index = 0
        while index < lines.count {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if trimmed.hasPrefix("```") {
                snapshot.hasCodeBlock = true
                index = skipCodeBlock(lines: lines, opening: trimmed, from: index, commandHints: &commandHints)
                continue
            }

            applyLineFeatures(of: trimmed, to: &snapshot)

            if isLikelyTableHeader(
                headerLine: line,
                separatorLine: index + 1 < lines.count ? lines[index + 1] : nil
            ) {
                snapshot.hasTable = true
            }

            index += 1
        }

        snapshot.links = extractMatches(
            in: raw,
            pattern: #"https?://[^\s<>()]+"#
        )
        snapshot.pathHints = pathHints(in: raw)

        snapshot.commandHints = Array(commandHints).sorted()
        return snapshot
    }

    private func skipCodeBlock(
        lines: [String], opening trimmed: String, from start: Int, commandHints: inout Set<String>
    ) -> Int {
        let language = String(trimmed.dropFirst(3))
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let isShellBlock = shellLanguages.contains(language)

        var index = start + 1
        while index < lines.count {
            let codeLine = lines[index]
            let codeTrimmed = codeLine.trimmingCharacters(in: .whitespaces)
            if codeTrimmed.hasPrefix("```") {
                break
            }
            if isShellBlock, !codeTrimmed.isEmpty, !codeTrimmed.hasPrefix("#") {
                commandHints.insert(codeTrimmed)
            }
            index += 1
        }
        return index + 1
    }

    private func applyLineFeatures(of trimmed: String, to snapshot: inout MessageSemanticSnapshot) {
        if matches(trimmed, pattern: #"^\s{0,3}#{1,6}\s+"#) {
            snapshot.hasHeading = true
        }

        if matches(trimmed, pattern: #"^\s*(?:[-*+]|\d+\.)\s+"#) {
            snapshot.hasList = true
        }

        if matches(trimmed, pattern: #"^\s*>\s?"#) {
            snapshot.hasBlockQuote = true
        }

        if matches(trimmed, pattern: #"^\s*[-*+]\s+\[[ xX]\]\s+"#) {
            snapshot.hasList = true
            snapshot.hasTaskList = true
        }

        if tickCount(in: trimmed) >= 2 {
            snapshot.hasInlineCode = true
        }

        if matches(trimmed, pattern: #"<[A-Za-z][^>]*>"#) {
            snapshot.unsupportedFeatures.insert(.htmlBlock)
        }

        if matches(trimmed, pattern: #"\$\$[^$]+\$\$|\$[^$\n]+\$"#) {
            snapshot.unsupportedFeatures.insert(.latexMath)
        }
    }

    private func pathHints(in raw: String) -> [String] {
        let absolutePaths = extractMatches(
            in: raw,
            pattern: #"(?:(?<=\s)|(?<=[：:])|^)(/[A-Za-z0-9._~\-]+(?:/[A-Za-z0-9._~\-]+)+)"#,
            captureGroup: 1
        )
        let relativePaths = extractMatches(
            in: raw,
            pattern: #"(?:(?<=\s)|(?<=[：:])|^)((?:\./|\.\./)[A-Za-z0-9._~\-/]+)"#,
            captureGroup: 1
        )
        return Array(Set(absolutePaths + relativePaths)).sorted()
    }

    private func matches(_ text: String, pattern: String) -> Bool {
        text.range(of: pattern, options: .regularExpression) != nil
    }

    private func tickCount(in text: String) -> Int {
        text.filter { $0 == "`" }.count
    }

    private func isLikelyTableHeader(headerLine: String, separatorLine: String?) -> Bool {
        guard let separatorLine, headerLine.contains("|") else { return false }
        let trimmedSeparator = separatorLine.trimmingCharacters(in: .whitespaces)
        return matches(
            trimmedSeparator,
            pattern: #"^\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?$"#
        )
    }

    private func extractMatches(
        in text: String,
        pattern: String,
        captureGroup: Int = 0
    ) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        let range = NSRange(text.startIndex..., in: text)

        let values: [String] = regex.matches(in: text, range: range).compactMap { match in
            guard let matchRange = Range(match.range(at: captureGroup), in: text) else { return nil }
            return String(text[matchRange])
                .trimmingCharacters(in: CharacterSet(charactersIn: ".,;:!?"))
        }
        return Array(Set(values)).sorted()
    }
}
