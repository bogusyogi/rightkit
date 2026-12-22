import Foundation

/// One provider key and the models to try with it, in order.
public struct TranscriptPolishCredential: Sendable, Equatable {
    public let provider: LLMProvider
    public let apiKey: String
    public let models: [String]

    public init(provider: LLMProvider, apiKey: String, models: [String]) {
        self.provider = provider
        self.apiKey = apiKey
        self.models = models
    }
}

/// Sends one transcript through the caller's own provider keys. The host supplies the prompts
/// and decides whether cloud permission allows the call; this client holds no keys of its own.
public struct TranscriptPolishClient: Sendable {
    public let userAgent: String
    public let outputGuard: PolishOutputGuard
    public let timeout: TimeInterval

    public init(userAgent: String, outputGuard: PolishOutputGuard, timeout: TimeInterval = 35) {
        self.userAgent = userAgent
        self.outputGuard = outputGuard
        self.timeout = timeout
    }

    public func polish(
        _ transcript: String,
        systemPrompt: String,
        userPrompt: @Sendable (String) -> String,
        credentials: [TranscriptPolishCredential]
    ) async throws -> String {
        let input = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty else { throw TranscriptPolishError.emptyTranscript }
        let usable = credentials.filter { !$0.apiKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        guard !usable.isEmpty else { throw TranscriptPolishError.noProviderKey }

        var keys: [String: String] = [:]
        var routes: [LLMRoute] = []
        for credential in usable {
            keys[credential.provider.id] = credential.apiKey
            for model in credential.models {
                routes.append(LLMRoute(provider: credential.provider, model: model))
            }
        }
        let request = ChatRequest(
            messages: [.system(systemPrompt), .user(userPrompt(input))],
            temperature: 0,
            maxTokens: Self.maxTokens(for: input),
            rejectTruncatedOutput: true,
            timeout: timeout
        )
        let client = LLMClient(credentials: StaticLLMCredentials(keys), userAgent: userAgent)
        let guardrail = outputGuard
        do {
            return try await client.complete(
                request,
                routes: routes,
                accept: { guardrail.normalized($0, input: input) }
            ).text
        } catch let error as LLMError {
            throw TranscriptPolishError(error)
        }
    }

    static func maxTokens(for input: String) -> Int {
        max(96, min(1_200, input.count / 2 + 96))
    }
}

/// Failure of a transcript polish call. The host supplies the wording.
public enum TranscriptPolishError: Error, Equatable, Sendable {
    case emptyTranscript
    case noProviderKey
    case badResponse
    case emptyProviderOutput
    case truncatedResponse
    case rejectedOutput
    case providerRejected(statusCode: Int)
    case providerFailed(String)

    public init(_ error: LLMError) {
        switch error {
        case .truncated: self = .truncatedResponse
        case .malformed: self = .badResponse
        case .emptyOutput: self = .emptyProviderOutput
        case .rejectedOutput: self = .rejectedOutput
        case let .status(code, _), let .auth(code, _): self = .providerRejected(statusCode: code)
        case .missingCredential: self = .noProviderKey
        case let .allRoutesFailed(attempts): self = .providerFailed(attempts.last?.reason ?? "")
        default: self = .providerFailed(String(describing: error))
        }
    }
}
