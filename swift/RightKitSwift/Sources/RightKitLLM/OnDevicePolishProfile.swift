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
    public var schema: @Sendable (_ mode: String) -> String
    public var instructions: @Sendable (_ mode: String) -> String
    public var message: @Sendable (OnDevicePolishFailure.Kind) -> String

    public init(
        tokenLimit: Int,
        newlines: NewlineSentinel,
        schema: @escaping @Sendable (_ mode: String) -> String,
        instructions: @escaping @Sendable (_ mode: String) -> String,
        message: @escaping @Sendable (OnDevicePolishFailure.Kind) -> String
    ) {
        self.tokenLimit = tokenLimit
        self.newlines = newlines
        self.schema = schema
        self.instructions = instructions
        self.message = message
    }

    public func polish(_ transcript: String, mode: String) async throws -> String {
        do {
            return try await OnDeviceTranscriptPolish.run(
                transcript,
                tokenLimit: tokenLimit,
                schema: schema(mode),
                mode: mode,
                instructions: instructions(mode),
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
