#if os(iOS)
import AppIntents
import Foundation

@available(iOS 26.4, *)
extension CancellableIntent {
    /// ``RecordingIntentRunner/stop()`` under the system's cancellation: a cancelled intent is
    /// reported to `cancelled` and cancels the recording.
    public func stopRecording(
        with runner: RecordingIntentRunner,
        cancelled: @escaping @Sendable (_ reason: String) -> Void
    ) async throws -> String {
        let stop: @Sendable () async throws -> String = { try await runner.stop() }
        return try await withIntentCancellationHandler(operation: stop, onCancel: { reason in
            cancelled(reason.debugDescription)
            Task { @MainActor in
                await runner.cancelAfterIntentCancellation()
            }
        })
    }
}

@available(iOS 27.0, *)
extension AppIntentError {
    /// `error` as the system reports it: itself, its own App Intents form, else `fallback`.
    public static func reporting(
        _ error: any Error, fallback: @autoclosure () -> AppIntentError
    ) -> AppIntentError {
        if let error = error as? AppIntentError {
            return error
        }
        if let error = error as? any CustomAppIntentErrorConvertible {
            return error.appIntentError
        }
        return fallback()
    }
}
#endif
