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

extension RecordingIntentActions {
    /// Runs a stop. A failure is given to `failed`, then thrown in the form `report` gives it.
    public static func reportingStop(
        _ stop: @MainActor () async throws -> String,
        failed: @MainActor (any Error) -> Void,
        report: @MainActor (any Error) -> any Error
    ) async throws -> String {
        do {
            return try await stop()
        } catch {
            failed(error)
            throw report(error)
        }
    }

    public enum ToggleResult: Equatable, Sendable {
        case stoppedByDriver(String)
        case stoppedAcrossProcesses(String)
        case started
    }

    /// Runs the action on the driver in this process, or queues it for the process that owns one.
    public static func dispatch<Driver>(
        driver: Driver?,
        crossProcess: () throws -> Void,
        willUseDriver: () -> Void,
        perform: @MainActor (Driver) async throws -> Void
    ) async throws {
        guard let driver else {
            try crossProcess()
            return
        }
        willUseDriver()
        try await perform(driver)
    }

    /// Before an intent starts recording: come to the foreground for a first permission request,
    /// then require permission. `stage` receives the telemetry stage names.
    public static func prepareStart(
        askForForeground: @MainActor () async throws -> Void,
        ensurePermission: @MainActor () async throws -> Void,
        stage: (String) -> Void
    ) async throws {
        stage("permission_context_entered")
        try await askForForeground()
        stage("permission_context_checked")
        try await ensurePermission()
        stage("permission_ready")
    }

    /// ``ForegroundStartRetry`` for an intent: only a background start whose failure the host says
    /// the foreground would help is retried.
    public static func startFromIntent(
        source: String,
        start: @MainActor (String) async throws -> Void,
        isBackground: @MainActor () -> Bool,
        mayContinue: @MainActor (Error) -> Bool,
        willContinue: @MainActor (_ source: String, _ error: Error) -> Void,
        continueInForeground: @MainActor (Error) async throws -> Void
    ) async throws {
        try await ForegroundStartRetry.start(
            source: source,
            start: start,
            shouldContinue: { isBackground() && mayContinue($0) },
            willContinue: { willContinue(source, $0) },
            continueInForeground: continueInForeground
        )
    }

    /// Busy refuses; recording stops where the recording lives; idle starts.
    public static func toggle(
        isBusy: Bool,
        isRecording: Bool,
        driver: (any RightKitRecordingDriver)?,
        driverIsRecording: Bool?,
        source: String,
        busy: @autoclosure () -> any Error,
        crossProcess: @MainActor (_ source: String) async throws -> String,
        start: @MainActor () async throws -> Void
    ) async throws -> ToggleResult {
        if isBusy { throw busy() }
        guard isRecording else {
            try await start()
            return .started
        }
        if let driver, RecordingStopRoute.toggleStop(driverIsRecording: driverIsRecording) == .driver {
            return .stoppedByDriver(try await driver.stopAndCopy(source: source))
        }
        return .stoppedAcrossProcesses(try await crossProcess(source))
    }
}
