#if canImport(UIKit) && !os(watchOS)
import Foundation
import NaturalLanguage
import UIKit

public struct TextCheckingIssue: Identifiable, Equatable, Sendable {
    /// `text` with this issue replaced, or nil when the text has changed since it was checked.
    public func applying(_ suggestion: String, to text: String) -> String? {
        guard let found = Range(range, in: text), String(text[found]) == word else { return nil }
        return text.replacingCharacters(in: found, with: suggestion)
    }

    public enum Kind: Equatable, Sendable {
        case spelling
        case grammar
    }

    public var id: String { "\(kind)-\(range.location)-\(range.length)" }
    public let range: NSRange
    public let kind: Kind
    public let word: String
    public let suggestions: [String]

    public init(range: NSRange, kind: Kind, word: String, suggestions: [String]) {
        self.range = range
        self.kind = kind
        self.word = word
        self.suggestions = suggestions
    }
}

@MainActor
public struct TextCheckingService {
    private let checker: UITextChecker

    public init(checker: UITextChecker? = nil) {
        self.checker = checker ?? UITextChecker()
    }

    public func check(text: String) -> [TextCheckingIssue] {
        guard !text.isEmpty else { return [] }

        let language = detectedLanguage(for: text)
        let nsText = text as NSString
        var issues: [TextCheckingIssue] = []
        var searchRange = NSRange(location: 0, length: nsText.length)

        while searchRange.length > 0 {
            let misspelledRange = checker.rangeOfMisspelledWord(
                in: text,
                range: searchRange,
                startingAt: searchRange.location,
                wrap: false,
                language: language
            )
            guard misspelledRange.location != NSNotFound else { break }

            let word = nsText.substring(with: misspelledRange)
            let guesses = checker.guesses(
                forWordRange: misspelledRange,
                in: text,
                language: language
            ) ?? []

            issues.append(
                TextCheckingIssue(
                    range: misspelledRange,
                    kind: .spelling,
                    word: word,
                    suggestions: guesses
                )
            )

            let nextLocation = misspelledRange.location + misspelledRange.length
            guard nextLocation < nsText.length else { break }
            searchRange = NSRange(location: nextLocation, length: nsText.length - nextLocation)
        }

        return issues
    }

    /// Waits for typing to pause, then reports the first issue that has a suggestion (nil for none or for text
    /// shorter than `minimumLength`). Cancelling the task reports nothing.
    public static func afterPause(
        in text: String,
        pause: Duration = .milliseconds(400),
        minimumLength: Int = 3,
        report: (TextCheckingIssue?) -> Void
    ) async {
        try? await Task.sleep(for: pause)
        guard !Task.isCancelled else { return }
        if text.count >= minimumLength {
            report(TextCheckingService().check(text: text).first(where: { !$0.suggestions.isEmpty }))
        } else {
            report(nil)
        }
    }

    private func detectedLanguage(for text: String) -> String {
        let recognizer = NLLanguageRecognizer()
        recognizer.processString(text)
        return recognizer.dominantLanguage?.rawValue ?? Locale.current.language.languageCode?.identifier ?? "en"
    }
}
#endif
