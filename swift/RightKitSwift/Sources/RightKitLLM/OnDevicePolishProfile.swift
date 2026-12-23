import Foundation

/// Why on-device polish failed, with the sentence the host wants shown.
public struct OnDevicePolishFailure: LocalizedError, Equatable, Sendable {
    public enum Kind: Equatable, Sendable { case emptyTranscript, contextTooLarge, unavailable, emptyOutput }

    public let kind: Kind
    public let message: String
    public var errorDescription: String? { message }

    public init(kind: Kind, message: String) {
        self.kind = kind
        self.message = message
    }
}

/// A host's on-device polish settings: prompts, request schema per mode, token limit and the text of
/// each failure.
@available(watchOS, unavailable)
public struct OnDevicePolishProfile: Sendable {
    public var tokenLimit: Int
    public var newlines: NewlineSentinel
    public var schemas: TranscriptRewriteSchemas
    public var prompts: TranscriptRewritePrompts
    public var message: @Sendable (OnDevicePolishFailure.Kind) -> String

    public init(
        tokenLimit: Int,
        newlines: NewlineSentinel,
        schemas: TranscriptRewriteSchemas,
        prompts: TranscriptRewritePrompts,
        message: @escaping @Sendable (OnDevicePolishFailure.Kind) -> String
    ) {
        self.tokenLimit = tokenLimit
        self.newlines = newlines
        self.schemas = schemas
        self.prompts = prompts
        self.message = message
    }

    public func polish(_ transcript: String, mode: TranscriptRewriteMode) async throws -> String {
        do {
            return try await OnDeviceTranscriptPolish.run(
                transcript,
                tokenLimit: tokenLimit,
                schema: schemas[mode],
                mode: mode.rawValue,
                instructions: prompts[mode],
                newlines: newlines
            )
        } catch {
            throw failure(for: error)
        }
    }

    /// Maps a model error to the host's failure; an error of any other kind is returned unchanged.
    func failure(for error: Error) -> Error {
        let kind: OnDevicePolishFailure.Kind
        switch error {
        case OnDeviceTranscriptPolishError.emptyTranscript: kind = .emptyTranscript
        case OnDeviceTranscriptPolishError.contextTooLarge: kind = .contextTooLarge
        case OnDeviceModelError.unavailable: kind = .unavailable
        case OnDeviceModelError.emptyOutput: kind = .emptyOutput
        default: return error
        }
        return OnDevicePolishFailure(kind: kind, message: message(kind))
    }
}
