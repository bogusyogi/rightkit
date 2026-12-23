import Foundation

/// The dispatch a recording App Intent performs. The intent types, their dialogs, errors and
/// telemetry stay with the host.
@MainActor
public enum RecordingIntentActions {
    public enum StopResult: Equatable, Sendable {
        /// Stopped by the recording driver in this process.
        case driver(String)
        /// Stopped by the process that owns the recording.
        case crossProcess(String)
    }

    /// Stops the recording where `route` says it lives. A driver route with no driver goes across
    /// processes.
    public static func stop(
        route: RecordingStopRoute,
        driver: (any RightKitRecordingDriver)?,
        source: String,
        busy: @autoclosure () -> any Error,
        crossProcess: @MainActor (_ source: String) async throws -> String
    ) async throws -> StopResult {
        if route == .rejectBusy { throw busy() }
        if route == .driver, let driver {
            return .driver(try await driver.stopAndCopy(source: source))
        }
        return .crossProcess(try await crossProcess(source))
    }

    /// After the system cancels a stop intent: cancel here, or ask the owning process to. Failures
    /// are dropped because there is no intent left to report them to.
    public static func cancelAfterIntentCancellation(
        driver: (any RightKitRecordingDriver)?,
        source: String,
        crossProcess: @MainActor (_ source: String) throws -> Void
    ) async {
        if let driver {
            try? await driver.cancel(source: source)
        } else {
            try? crossProcess(source)
        }
    }

    /// For a start that already came back to the foreground (`source` ends in `_foreground`), waits
    /// up to `timeoutNanoseconds` for the app to become active. Returns the milliseconds waited, or
    /// nil for any other source.
    public static func waitForForeground(
        source: String,
        isAppActive: @MainActor () -> Bool,
        didBecomeActive: Notification.Name,
        timeoutNanoseconds: UInt64 = 2_000_000_000
    ) async -> Int? {
        guard source.hasSuffix("_foreground") else { return nil }
        guard !isAppActive() else { return 0 }
        let waitStart = Date()
        await NotificationWait.first(named: didBecomeActive, timeoutNanoseconds: timeoutNanoseconds)
        return Int((Date().timeIntervalSince(waitStart) * 1000).rounded())
    }
}
