import Foundation

public struct MessageLinkNormalizer: Sendable {
    public static let live = MessageLinkNormalizer()

    private let fileScheme: String

    /// - Parameter fileScheme: the URL scheme of file links, `<scheme>://open?ref=`.
    public init(fileScheme: String = "file-ref") {
        self.fileScheme = fileScheme
    }

    public func normalize(_ raw: String) -> String {
        // Fenced blocks pass through byte for byte; only the prose between them is rewritten.
        splitFencedBlocks(raw)
            .map { $0.isCode ? $0.text : normalizeProse($0.text) }
            .joined(separator: "\n")
    }

    private func normalizeProse(_ raw: String) -> String {
        guard !raw.isEmpty else { return raw }
        var output = collapseNestedMarkdownLinks(raw)
        output = unwrapBacktickedMarkdownLinks(output)
        output = normalizeExistingFileMarkdownLinks(output)
        output = linkBacktickedFilePaths(in: output)
        output = linkBacktickedURLs(in: output)
        output = linkBareFilePaths(in: output)
        output = linkBareURLs(in: output)
        return output
    }

    private func linkBacktickedFilePaths(in text: String) -> String {
        replaceMatches(
            in: text,
            pattern: #"`(?:/|\.\./|\./|[A-Za-z0-9._-]+/)[A-Za-z0-9._~\-/]*\.[A-Za-z0-9._-]+"#
                + #"(?::\d+(?::\d+)?)?(?:#L\d+(?:C\d+)?)?`"#,
            protectedRanges: collectProtectedRanges(in: text),
            transform: { candidate in
                guard let stripped = stripBackticks(candidate) else { return nil }
                let (core, trailing) = splitTrailingPunctuation(stripped)
                guard !core.isEmpty else { return nil }
                guard let destination = makeFileURLString(ref: core) else {
                    return nil
                }
                return "[\(core)](\(destination))\(trailing)"
            }
        )
    }

    private func linkBacktickedURLs(in text: String) -> String {
        replaceMatches(
            in: text,
            pattern: #"`https?://[^\s<>()`]+`"#,
            protectedRanges: collectProtectedRanges(in: text),
            transform: { candidate in
                guard let stripped = stripBackticks(candidate) else { return nil }
                let (core, trailing) = splitTrailingPunctuation(stripped)
                guard !core.isEmpty else { return nil }
                return "[\(core)](\(core))\(trailing)"
            }
        )
    }

    private func linkBareFilePaths(in text: String) -> String {
        replaceMatches(
            in: text,
            pattern: #"(?:(?<=\s)|(?<=^)|(?<=[\("']))((?:/|\.\./|\./|[A-Za-z0-9._-]+/)[A-Za-z0-9._~\-/]*\.[A-Za-z0-9._-]+"#
                + #"(?::\d+(?::\d+)?)?(?:#L\d+(?:C\d+)?)?)"#,
            protectedRanges: collectProtectedRanges(in: text),
            transform: { candidate in
                guard !candidate.contains("http://"), !candidate.contains("https://") else {
                    return nil
                }
                let (core, trailing) = splitTrailingPunctuation(candidate)
                guard !core.isEmpty else { return nil }
                guard let destination = makeFileURLString(ref: core) else {
                    return nil
                }
                return "[\(core)](\(destination))\(trailing)"
            }
        )
    }

    private func linkBareURLs(in text: String) -> String {
        replaceMatches(
            in: text,
            pattern: #"https?://[^\s<>()`]+"#,
            protectedRanges: collectProtectedRanges(in: text),
            transform: { candidate in
                if isAlreadyMarkdownLink(url: candidate, in: text) {
                    return nil
                }
                let (core, trailing) = splitTrailingPunctuation(candidate)
                guard !core.isEmpty else { return nil }
                return "[\(core)](\(core))\(trailing)"
            }
        )
    }

    private func unwrapBacktickedMarkdownLinks(_ text: String) -> String {
        let scheme = NSRegularExpression.escapedPattern(for: fileScheme)
        let pattern = #"`(\[[^\]\n]+\]\((?:"# + scheme + #"://open\?ref=[^)\n]+|https?://[^)\n]+)\))`"#
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else {
            return text
        }

        var output = text
        let matches = matchesOutsideCode(regex, in: output)
        for match in matches.reversed() {
            let fullRange = match.range(at: 0)
            let innerRange = match.range(at: 1)
            guard
                fullRange.location != NSNotFound,
                let swiftFullRange = Range(fullRange, in: output),
                let swiftInnerRange = Range(innerRange, in: output)
            else {
                continue
            }
            let inner = String(output[swiftInnerRange])
            output.replaceSubrange(swiftFullRange, with: inner)
        }
        return output
    }

    private func normalizeExistingFileMarkdownLinks(_ text: String) -> String {
        let scheme = NSRegularExpression.escapedPattern(for: fileScheme)
        let pattern = #"\[([^\]\n]+)\]\(("# + scheme + #"://open\?ref=[^)\n]+)\)"#
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else {
            return text
        }

        var output = text
        let matches = matchesOutsideCode(regex, in: output)
        for match in matches.reversed() {
            let fullRange = match.range(at: 0)
            let labelRange = match.range(at: 1)
            let destinationRange = match.range(at: 2)
            guard
                fullRange.location != NSNotFound,
                let swiftFullRange = Range(fullRange, in: output),
                let swiftLabelRange = Range(labelRange, in: output),
                let swiftDestinationRange = Range(destinationRange, in: output)
            else {
                continue
            }

            let rawLabel = String(output[swiftLabelRange])
            let label = unwrapInlineCodeLabel(rawLabel)
            let destination = String(output[swiftDestinationRange])
            guard let ref = extractFileRef(from: destination),
                  let normalizedDestination = makeFileURLString(ref: ref)
            else {
                continue
            }
            output.replaceSubrange(swiftFullRange, with: "[\(label)](\(normalizedDestination))")
        }
        return output
    }

    private func collapseNestedMarkdownLinks(_ text: String) -> String {
        let pattern = #"\[\[([^\]\n]+)\]\(([^)\n]+)\)\]\(([^)\n]+)\)"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else {
            return text
        }

        var output = text
        while true {
            let matches = matchesOutsideCode(regex, in: output)
            guard !matches.isEmpty else { break }
            for match in matches.reversed() {
                let fullRange = match.range(at: 0)
                let labelRange = match.range(at: 1)
                let innerURLRange = match.range(at: 2)
                guard
                    fullRange.location != NSNotFound,
                    let swiftFullRange = Range(fullRange, in: output),
                    let swiftLabelRange = Range(labelRange, in: output),
                    let swiftInnerURLRange = Range(innerURLRange, in: output)
                else {
                    continue
                }
                let label = output[swiftLabelRange]
                let innerURL = output[swiftInnerURLRange]
                output.replaceSubrange(swiftFullRange, with: "[\(label)](\(innerURL))")
            }
        }
        return output
    }

    private func makeFileURLString(ref: String) -> String? {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        guard let encodedRef = ref.addingPercentEncoding(withAllowedCharacters: allowed) else {
            return nil
        }
        return "\(fileScheme)://open?ref=\(encodedRef)"
    }

    private func extractFileRef(from destination: String) -> String? {
        if let components = URLComponents(string: destination),
           let value = components.queryItems?.first(where: { $0.name == "ref" })?.value {
            return value.removingPercentEncoding ?? value
        }

        guard let refRange = destination.range(of: "ref=", options: [.caseInsensitive]) else {
            return nil
        }
        let raw = String(destination[refRange.upperBound...])
        return raw.removingPercentEncoding ?? raw
    }

    private func unwrapInlineCodeLabel(_ label: String) -> String {
        guard label.count >= 2, label.hasPrefix("`"), label.hasSuffix("`") else {
            return label
        }
        return String(label.dropFirst().dropLast())
    }

    private func stripBackticks(_ candidate: String) -> String? {
        guard candidate.count >= 2, candidate.hasPrefix("`"), candidate.hasSuffix("`") else {
            return nil
        }
        return String(candidate.dropFirst().dropLast())
    }

    private func collectProtectedRanges(in text: String) -> [NSRange] {
        var ranges: [NSRange] = []

        let markdownLinkPattern = #"!?\[[^\]\n]+\]\([^\)\n]+\)"#
        if let regex = try? NSRegularExpression(pattern: markdownLinkPattern) {
            let all = regex.matches(in: text, range: NSRange(text.startIndex..., in: text))
            ranges.append(contentsOf: all.map(\.range))
        }

        return mergeOverlappingRanges(ranges)
    }

    private func splitFencedBlocks(_ text: String) -> [(text: String, isCode: Bool)] {
        // A fence may sit in a quote or a list item. A backtick fence has no backtick after it.
        let opening = #"^[ \t>]*(?:(?:[-*+]|\d+[.)])[ \t]+)?(`{3,}(?=[^`]*$)|~{3,})"#
        var segments: [(lines: [String], isCode: Bool)] = []
        var fence: String?
        for line in text.components(separatedBy: "\n") {
            var isCode = fence != nil
            if let open = fence {
                let closing = #"^[ \t>]*"# + open + String(open.prefix(1)) + #"*[ \t\r]*$"#
                if line.range(of: closing, options: .regularExpression) != nil { fence = nil }
            } else if let found = line.range(of: opening, options: .regularExpression) {
                let marker = line[found].reversed().prefix { $0 == line[found].last }
                fence = String(marker)
                isCode = true
            }
            if segments.last?.isCode == isCode {
                segments[segments.count - 1].lines.append(line)
            } else {
                segments.append((lines: [line], isCode: isCode))
            }
        }
        return segments.map { (text: $0.lines.joined(separator: "\n"), isCode: $0.isCode) }
    }

    /// Inline code: a run of backticks up to the next run of the same length in the paragraph.
    private func inlineCodeRanges(in text: String) -> [NSRange] {
        let pattern = #"(?<![\\`])(`+)(?!`)(?:(?!\n[ \t\r]*\n)[\s\S])*?(?<!`)\1(?!`)"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        return regex.matches(in: text, range: NSRange(text.startIndex..., in: text)).map(\.range)
    }

    /// Matches that do not start inside inline code. One that is a whole span still counts.
    private func matchesOutsideCode(_ regex: NSRegularExpression, in text: String) -> [NSTextCheckingResult] {
        let code = inlineCodeRanges(in: text)
        return regex.matches(in: text, range: NSRange(text.startIndex..., in: text)).filter { match in
            !code.contains { match.range.location > $0.location && match.range.location < NSMaxRange($0) }
        }
    }

    private func mergeOverlappingRanges(_ ranges: [NSRange]) -> [NSRange] {
        guard !ranges.isEmpty else { return [] }
        let sorted = ranges.sorted { lhs, rhs in
            if lhs.location == rhs.location {
                return lhs.length < rhs.length
            }
            return lhs.location < rhs.location
        }

        var merged: [NSRange] = [sorted[0]]
        for current in sorted.dropFirst() {
            guard let last = merged.last else {
                merged.append(current)
                continue
            }
            let lastEnd = last.location + last.length
            let currentEnd = current.location + current.length
            if current.location <= lastEnd {
                merged[merged.count - 1] = NSRange(
                    location: last.location,
                    length: max(lastEnd, currentEnd) - last.location
                )
            } else {
                merged.append(current)
            }
        }
        return merged
    }

    private func splitTrailingPunctuation(_ raw: String) -> (String, String) {
        let trailingSet = CharacterSet(charactersIn: ".,;:!?)]}`，。；：！？）】》」』”’")
        var core = raw
        var trailing = ""

        while let scalar = core.unicodeScalars.last, trailingSet.contains(scalar) {
            trailing.insert(Character(scalar), at: trailing.startIndex)
            core.removeLast()
        }

        return (core, trailing)
    }

    private func isAlreadyMarkdownLink(url: String, in text: String) -> Bool {
        text.contains("](\(url))")
    }
}

extension MessageLinkNormalizer {
    private func replaceMatches(
        in text: String,
        pattern: String,
        protectedRanges: [NSRange],
        transform: (String) -> String?
    ) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern) else {
            return text
        }

        var result = text
        let code = inlineCodeRanges(in: text)
        let matches = regex.matches(in: text, range: NSRange(text.startIndex..., in: text))
        for match in matches.reversed() {
            let range: NSRange
            if match.numberOfRanges > 1 {
                range = match.range(at: 1)
            } else {
                range = match.range(at: 0)
            }
            guard range.location != NSNotFound else { continue }
            if protectedRanges.contains(where: { NSIntersectionRange($0, range).length > 0 }) {
                continue
            }
            // Only a pass that takes a whole code span may touch code.
            if code.contains(where: { NSIntersectionRange($0, range).length > 0 && $0 != range }) {
                continue
            }
            guard let swiftRange = Range(range, in: result) else { continue }
            let candidate = String(result[swiftRange])
            guard let replacement = transform(candidate) else { continue }
            result.replaceSubrange(swiftRange, with: replacement)
        }

        return result
    }
}
