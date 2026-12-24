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

@available(iOS 17.0, *)
extension RecordingIntentRunner {
    /// The body of a stop intent. Where the system can cancel the intent, the stop runs under that
    /// cancellation. A failure is traced, then thrown as this OS version reports it: from iOS 27 an
    /// `AppIntentError`, with `unreportableFailure` for an error that has no App Intents form.
    public func stop(
        from intent: some AppIntent,
        unreportableFailure: String,
        cancelled: @escaping @Sendable (_ reason: String) -> Void
    ) async throws -> String {
        try await RecordingIntentActions.reportingStop(
            {
                if #available(iOS 26.4, *), let cancellable = intent as? any CancellableIntent {
                    return try await cancellable.stopRecording(with: self, cancelled: cancelled)
                }
                return try await self.stop()
            },
            failed: { self.traceFailure("stop", error: $0) },
            report: { error in
                if #available(iOS 27.0, *) {
                    return AppIntentError.reporting(
                        error, fallback: AppIntentError(description: .init(stringLiteral: unreportableFailure)))
                }
                return error
            }
        )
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
