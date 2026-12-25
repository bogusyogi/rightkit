import Foundation

/// What an engine answered a question with.
public struct EngineAnswer: Decodable, Sendable, Equatable {
    public let answer: String
    public let provider: String?

    public init(answer: String, provider: String?) {
        self.answer = answer
        self.provider = provider
    }
}

/// A question that was not answered; `message` is what to show.
public struct EngineAskFailure: Error, Sendable, Equatable {
    public let message: String

    public init(message: String) {
        self.message = message
    }
}

/// The host's words for the failures the engine does not word itself.
public struct EngineAskWords: Sendable {
    public var notRunning: String
    public var unanswered: @Sendable (_ reason: String) -> String

    public init(notRunning: String, unanswered: @escaping @Sendable (String) -> String) {
        self.notRunning = notRunning
        self.unanswered = unanswered
    }
}

/// Puts one question to the engine's assistant.
public enum EngineAsk {
    /// The engine's own message is kept, except when it is not running.
    public static func failure(for error: any Error, words: EngineAskWords) -> EngineAskFailure {
        guard let error = error as? EngineError else {
            return EngineAskFailure(message: words.unanswered(error.localizedDescription))
        }
        let stopped = error.code == "engine_off" || error.code == "engine_unavailable"
        return EngineAskFailure(message: stopped ? words.notRunning : error.message)
    }

    public static func ask(
        _ question: String, method: String, words: EngineAskWords,
        call: @Sendable (_ method: String, _ params: Data) async throws -> Data
    ) async throws -> EngineAnswer {
        let params = try JSONSerialization.data(withJSONObject: ["question": question])
        do {
            return try JSONDecoder().decode(EngineAnswer.self, from: try await call(method, params))
        } catch {
            throw failure(for: error, words: words)
        }
    }
}
