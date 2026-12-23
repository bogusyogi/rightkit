import Foundation
import RightKitStore

/// Commands an extension or intent hands to the process that owns the recording.
@MainActor
public enum DictationIntentCommands {
    /// Returns nil when the app takes the action itself; throws `rejected` when the queue refuses it.
    @discardableResult
    public static func submit(
        _ kind: DictationShortcutKind,
        source: String,
        queue: () -> DictationCommandQueue,
        expectedSessionID: () -> String?,
        savePendingAction: () -> Void,
        wake: () -> Void,
        trace: (_ event: String, _ fields: [String: Any]) -> Void,
        rejected: @autoclosure () -> any Error
    ) throws -> DictationCommand? {
        let submission = DictationCommandSubmission.submit(
            kind,
            source: source,
            queue: queue,
            expectedSessionID: expectedSessionID,
            savePendingAction: savePendingAction,
            wake: wake
        )
        switch submission {
        case .handedToApp:
            return nil
        case let .queued(command):
            return command
        case let .rejected(action):
            trace("dictation_submit_rejected", [
                "action": action.rawValue,
                "source": source,
                "reason": "app_group_lock_unavailable",
            ])
            throw rejected()
        }
    }

    /// Stops through the owner and waits for its transcript. The state is read before the command is
    /// sent, so the result of this stop can be told from an earlier one.
    public static func stop(
        baseline: () -> DictationSnapshot?,
        submit: () throws -> DictationCommand?,
        rejected: @autoclosure () -> any Error,
        wait: @MainActor (DictationCommand, DictationSnapshot?) async throws -> String,
        failure: (DictationStopRequestError) -> any Error
    ) async throws -> String {
        let before = baseline()
        guard let command = try submit() else { throw rejected() }
        do {
            return try await wait(command, before)
        } catch let error as DictationResultWaitError {
            throw failure(DictationStopRequestError(error))
        }
    }
}
