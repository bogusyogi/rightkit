import Foundation

/// The `SCHEMA` / `MODE` / `SOURCE_JSON` request envelope. The source travels as a JSON string so
/// that dictated text cannot pose as a control line.
public enum TranscriptEnvelope {
    public static func prompt(schema: String, mode: String, source: String) -> String {
        let sourceJSON = (try? JSONSerialization.data(withJSONObject: source, options: [.fragmentsAllowed]))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "\"\""
        return "SCHEMA:\(schema)\nMODE:\(mode)\nSOURCE_JSON:\(sourceJSON)"
    }
}

public enum OnDeviceTranscriptPolishError: Error, Equatable, Sendable {
    case emptyTranscript
    case contextTooLarge
}

/// Polishes one transcript on the device. Model errors surface as ``OnDeviceModelError``.
@available(watchOS, unavailable)
public enum OnDeviceTranscriptPolish {
    public static func checkedInput(_ transcript: String, tokenLimit: Int) throws -> String {
        let input = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty else { throw OnDeviceTranscriptPolishError.emptyTranscript }
        guard OnDeviceLanguageModel.estimatedContextTokens(input) <= tokenLimit else {
            throw OnDeviceTranscriptPolishError.contextTooLarge
        }
        return input
    }

    public static func run(
        _ transcript: String,
        tokenLimit: Int,
        schema: String,
        mode: String,
        instructions: String,
        newlines: NewlineSentinel
    ) async throws -> String {
        let input = try checkedInput(transcript, tokenLimit: tokenLimit)
        return try await OnDeviceLanguageModel.respond(
            instructions: instructions,
            prompt: TranscriptEnvelope.prompt(schema: schema, mode: mode, source: newlines.encode(input)),
            postprocess: { newlines.decode($0) }
        )
    }
}

/// Where one AI polish goes once the user is known to be entitled.
public enum AIPolishRoute {
    case onDevice(run: @MainActor () async throws -> String)
    /// Text leaves the device only through `send`, and only when `hasConsent` answers true.
    case cloud(hasConsent: @MainActor () -> Bool, send: @MainActor () async throws -> String)
    case localOnly
}

public enum AIPolishResult {
    /// The user has AI polish off.
    case disabled(String)
    /// Not entitled, or no usable provider.
    case local(String)
    case consentMissing(String)
    case failed(String, Error)
    case onDevice(String)
    case cloud(String)
}

/// The gate order for AI polish: the user's switch, then entitlement, then provider consent. Every
/// refusal and every failure ends in the local cleanup.
public enum AIPolishFlow {
    @MainActor
    public static func run(
        enabled: Bool,
        isEntitled: @MainActor () async -> Bool,
        route: @MainActor () -> AIPolishRoute,
        local: @MainActor () -> String
    ) async -> AIPolishResult {
        guard enabled else { return .disabled(local()) }
        guard await isEntitled() else { return .local(local()) }
        switch route() {
        case let .onDevice(run):
            do { return .onDevice(try await run()) } catch { return .failed(local(), error) }
        case let .cloud(hasConsent, send):
            guard hasConsent() else { return .consentMissing(local()) }
            do { return .cloud(try await send()) } catch { return .failed(local(), error) }
        case .localOnly:
            return .local(local())
        }
    }
}
