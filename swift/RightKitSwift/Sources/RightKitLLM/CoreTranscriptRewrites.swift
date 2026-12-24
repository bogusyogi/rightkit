import Foundation

/// The cloud rewrite instructions and models held by a host's native engine. The engine's symbols
/// live in the host's static library, so the host passes them in; every returned string is released
/// with `free`.
public struct CoreTranscriptRewrites: Sendable {
    public typealias InstructionsFunction = (UInt8) -> UnsafeMutablePointer<CChar>?
    public typealias ModelsFunction = (UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
    public typealias FreeFunction = (UnsafeMutablePointer<CChar>) -> Void

    public let prompts: TranscriptRewritePrompts
    private let models: [BYOKCloudProvider: [String]]

    /// Reads everything once. The values are compile-time constants of the engine, so a missing one
    /// means the engine and this package disagree, and the process stops.
    public init(instructions: InstructionsFunction, models: ModelsFunction, free: FreeFunction) {
        func take(_ value: UnsafeMutablePointer<CChar>?) -> String {
            guard let value else { preconditionFailure("The engine has no value for this rewrite.") }
            defer { free(value) }
            return String(cString: value)
        }
        prompts = TranscriptRewritePrompts(
            polish: take(instructions(AITransformMode.polish.rawValue)),
            prompt: take(instructions(AITransformMode.prompt.rawValue)),
            summarize: take(instructions(AITransformMode.summarize.rawValue))
        )
        var table: [BYOKCloudProvider: [String]] = [:]
        for provider in BYOKCloudProvider.allCases {
            let json = provider.rawValue.withCString { take(models($0)) }
            guard let list = try? JSONDecoder().decode([String].self, from: Data(json.utf8)) else {
                preconditionFailure("The engine's model list is not a JSON array.")
            }
            table[provider] = list
        }
        self.models = table
    }

    /// The user's own key for `provider`, with the models to try with it in order.
    public func credential(for provider: BYOKCloudProvider, apiKey: String) -> TranscriptPolishCredential {
        TranscriptPolishCredential(provider: provider.llmProvider, apiKey: apiKey, models: models[provider] ?? [])
    }
}
