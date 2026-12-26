#if !os(watchOS)
import Foundation

public struct LocalSessionSearchResult: Identifiable, Equatable, Sendable {
    public var id: String { sessionId }
    public let sessionId: String
    public let title: String
    public let snippet: String
    public let score: Int
}

public struct LocalSessionSearchIndex {
    public struct Source: Sendable {
        public let id: String
        public let title: String
        public let texts: [String]

        public init(id: String, title: String, texts: [String]) {
            self.id = id
            self.title = title
            self.texts = texts
        }
    }

    private struct Document {
        let sessionId: String
        let title: String
        let titleTokens: [String]
        let bodyTokens: [[String]]
        let bodyText: [String]
    }

    private let documents: [Document]

    public init(sources: [Source]) {
        documents = sources.map { session in
            Document(
                sessionId: session.id,
                title: session.title,
                titleTokens: Self.tokenize(session.title),
                bodyTokens: session.texts.map { Self.tokenize($0) },
                bodyText: session.texts
            )
        }
    }

    private static func tokenize(_ text: String) -> [String] {
        text.lowercased()
            .components(separatedBy: CharacterSet.alphanumerics.inverted)
            .filter { !$0.isEmpty }
    }

    public func search(_ query: String) -> [LocalSessionSearchResult] {
        let queryTokens = Self.tokenize(query)
        guard !queryTokens.isEmpty else { return [] }

        var results: [LocalSessionSearchResult] = []
        for document in documents {
            var bestScore = 0
            var bestSnippet: String?

            let titleMatches = queryTokens.filter { token in
                document.titleTokens.contains { $0.contains(token) }
            }.count
            if titleMatches > 0 {
                bestScore = max(bestScore, titleMatches * 10)
                bestSnippet = document.title
            }

            for (index, tokens) in document.bodyTokens.enumerated() {
                let matches = queryTokens.filter { token in
                    tokens.contains { $0.contains(token) }
                }.count
                guard matches > 0 else { continue }
                let score = matches * 3
                if score > bestScore {
                    bestScore = score
                    bestSnippet = document.bodyText[index]
                }
            }

            guard bestScore > 0 else { continue }
            let snippet = (bestSnippet ?? document.title)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            results.append(
                LocalSessionSearchResult(
                    sessionId: document.sessionId,
                    title: document.title,
                    snippet: String(snippet.prefix(140)),
                    score: bestScore
                )
            )
        }

        return results.sorted { lhs, rhs in
            lhs.score == rhs.score ? lhs.title < rhs.title : lhs.score > rhs.score
        }
    }
}
#endif
