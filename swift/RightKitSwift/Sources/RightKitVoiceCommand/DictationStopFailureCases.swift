import Foundation
import RightKitStore

/// The cases a host's intent error has for a stop asked of another process. An enum with cases of
/// these names conforms without writing anything; the host keeps the type and its wording.
public protocol DictationStopFailureCases: Error {
    static var commandRejected: Self { get }
    static var commandResultTimedOut: Self { get }
    static var notRecording: Self { get }
    static func commandResultFailed(code: String) -> Self
    static var commandResultCancelled: Self { get }
    static var staleCommandResult: Self { get }
}

extension DictationStopFailureCases {
    init(_ failure: DictationStopRequestError) {
        switch failure {
        case .rejected: self = .commandRejected
        case .timedOut: self = .commandResultTimedOut
        case .notRecording: self = .notRecording
        case let .failed(code): self = .commandResultFailed(code: code)
        case .cancelled: self = .commandResultCancelled
        case .staleResult: self = .staleCommandResult
        }
    }
}

extension DictationIntentCommands {
    /// ``stop(baseline:submit:rejected:wait:failure:)`` throwing the host's `Failure` cases.
    public static func stop<Failure: DictationStopFailureCases>(
        reporting _: Failure.Type,
        baseline: () -> DictationSnapshot?,
        submit: () throws -> DictationCommand?,
        wait: @MainActor (DictationCommand, DictationSnapshot?) async throws -> String
    ) async throws -> String {
        try await stop(
            baseline: baseline,
            submit: submit,
            rejected: Failure.commandRejected,
            wait: wait,
            failure: { Failure($0) }
        )
    }
}
