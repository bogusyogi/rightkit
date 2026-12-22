import Foundation

/// Where a stop (or the stop half of a toggle) has to run.
public enum RecordingStopRoute: Equatable, Sendable {
    case rejectBusy
    /// Call the in-process recording driver.
    case driver
    /// Queue a command for the process that owns the recording, and wait for its result.
    case crossProcess

    public static func stop(isBusy: Bool, isRecording: Bool, driverIsRecording: Bool?) -> RecordingStopRoute {
        if isBusy { return .rejectBusy }
        guard let driverIsRecording else { return .crossProcess }
        if isRecording, !driverIsRecording { return .crossProcess }
        return .driver
    }

    /// For a toggle already known to be stopping an active recording.
    public static func toggleStop(driverIsRecording: Bool?) -> RecordingStopRoute {
        driverIsRecording == true ? .driver : .crossProcess
    }
}

/// Microphone permission as reached from an App Intent, with the "already asked to come to the
/// foreground" marker kept in the App Group so a relaunched intent does not ask twice.
@MainActor
public struct RecordingIntentPermissionFlow {
    public enum Phase: String {
        case idle
        case awaitingPermission
    }

    private let suiteName: String
    private let key: String

    public init(suiteName: String, key: String) {
        self.suiteName = suiteName
        self.key = key
    }

    public var phase: Phase {
        UserDefaults(suiteName: suiteName)?.string(forKey: key).flatMap(Phase.init(rawValue:)) ?? .idle
    }

    public func setPhase(_ phase: Phase) {
        UserDefaults(suiteName: suiteName)?.set(phase.rawValue, forKey: key)
    }

    /// Run before `ensurePermission` when the intent may be in the background.
    public func continueInForegroundIfNeeded(
        isBackground: Bool,
        continueInForeground: @MainActor () async throws -> Void
    ) async throws {
        guard RightKitMicrophonePermissionHandshake.status() == .undetermined, isBackground, phase == .idle else { return }
        setPhase(.awaitingPermission)
        try await continueInForeground()
    }

    /// `foregroundContinuation` returns the error to throw to bring the app forward, or nil when
    /// the host offers none. `denied` is thrown for a refused or failed request.
    public func ensurePermission(
        foregroundContinuation: (() -> Error?),
        denied: Error
    ) async throws {
        let permission = RightKitMicrophonePermissionHandshake.status()
        if permission == .granted {
            setPhase(.idle)
            return
        }
        if permission == .denied {
            setPhase(.idle)
            throw denied
        }
        if phase == .idle {
            setPhase(.awaitingPermission)
            if let continuation = foregroundContinuation() {
                throw continuation
            }
        }
        defer { setPhase(.idle) }
        do {
            try await RightKitMicrophonePermissionHandshake.request()
        } catch {
            throw denied
        }
    }
}

public enum ForegroundStartRetry {
    /// Start recording; when the system refuses it in the background and the host says the
    /// foreground would help, ask to continue there and start once more.
    @MainActor
    public static func start(
        source: String,
        start: @MainActor (String) async throws -> Void,
        shouldContinue: @MainActor (Error) -> Bool,
        willContinue: @MainActor (Error) -> Void,
        continueInForeground: @MainActor (Error) async throws -> Void
    ) async throws {
        do {
            try await start(source)
        } catch {
            guard shouldContinue(error) else { throw error }
            willContinue(error)
            try await continueInForeground(error)
            try await start(source + "_foreground")
        }
    }
}
