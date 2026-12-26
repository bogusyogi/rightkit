/// The three AI rewrites of a dictated transcript. Raw values are the request's wire names.
public enum TranscriptRewriteMode: String, Equatable, Sendable {
    case polish = "L1"
    case prompt = "L2"
    case summarize = "L3"

    public init(_ transform: AITransformMode) {
        switch transform {
        case .polish: self = .polish
        case .prompt: self = .prompt
        case .summarize: self = .summarize
        }
    }
}

/// The host's instructions for each rewrite.
public struct TranscriptRewritePrompts: Sendable {
    public var polish: String
    public var prompt: String
    public var summarize: String

    public init(polish: String, prompt: String, summarize: String) {
        self.polish = polish
        self.prompt = prompt
        self.summarize = summarize
    }

    public subscript(mode: TranscriptRewriteMode) -> String {
        switch mode {
        case .polish: polish
        case .prompt: prompt
        case .summarize: summarize
        }
    }
}

/// The request envelope's schema name: polish has its own, the other rewrites share one.
public struct TranscriptRewriteSchemas: Sendable {
    public var polish: String
    public var other: String

    public init(polish: String, other: String) {
        self.polish = polish
        self.other = other
    }

    public subscript(mode: TranscriptRewriteMode) -> String { mode == .polish ? polish : other }
}

/// A host's cloud rewrite over the user's own keys.
public struct CloudTranscriptRewriter: Sendable {
    public var client: TranscriptPolishClient
    public var schemas: TranscriptRewriteSchemas
    public var prompts: TranscriptRewritePrompts

    public init(client: TranscriptPolishClient, schemas: TranscriptRewriteSchemas, prompts: TranscriptRewritePrompts) {
        self.client = client
        self.schemas = schemas
        self.prompts = prompts
    }

    /// A rewriter that refuses an answer repeating the request envelope of `schemas`.
    public init(userAgent: String, schemas: TranscriptRewriteSchemas, prompts: TranscriptRewritePrompts) {
        let schema = schemas.polish.lowercased().commonPrefix(with: schemas.other.lowercased())
        self.init(
            client: TranscriptPolishClient(
                userAgent: userAgent,
                outputGuard: PolishOutputGuard(
                    envelopeSchemaPrefix: "schema:" + schema,
                    envelopeMarkers: ["\nmode:l", "\nsource_json:"]
                )
            ),
            schemas: schemas,
            prompts: prompts
        )
    }

    public func userPrompt(_ input: String, mode: TranscriptRewriteMode) -> String {
        TranscriptEnvelope.prompt(schema: schemas[mode], mode: mode.rawValue, source: input)
    }

    public func polish(
        _ transcript: String, mode: TranscriptRewriteMode, credentials: [TranscriptPolishCredential]
    ) async throws -> String {
        try await client.polish(
            transcript,
            systemPrompt: prompts[mode],
            userPrompt: { userPrompt($0, mode: mode) },
            credentials: credentials
        )
    }
}
