#if os(iOS)
import AppIntents
#endif
import Foundation
import RightKitStore

/// The bodies of a host's start, stop, cancel and toggle App Intents. The host keeps the intent
/// types, so App Intents metadata is read from its own target, and keeps their dialogs and errors.
/// The driver and foreground hooks are those of ``RightKitRecordingBridge``.
@MainActor
public struct RecordingIntentRunner {
    /// The names telemetry records for each action.
    public struct ActionNames: Sendable {
        public var start: String
        public var stopAndCopy: String
        public var cancel: String
        public var toggle: String

        public init(start: String, stopAndCopy: String, cancel: String, toggle: String) {
            self.start = start
            self.stopAndCopy = stopAndCopy
            self.cancel = cancel
            self.toggle = toggle
        }
    }

    private let names: ActionNames
    private let permissionFlow: RecordingIntentPermissionFlow
    private let busy: any Error
    private let permissionDenied: any Error
    private let snapshot: @MainActor () -> DictationSnapshot?
    private let ownerLease: @MainActor () -> AppGroupOwnerLease?
    private let ownerLeaseTTL: TimeInterval
    private let queueStart: @MainActor (String) throws -> Void
    private let queueCancel: @MainActor (String) throws -> Void
    private let stopAcrossProcesses: @MainActor (String) async throws -> String
    private let trace: @MainActor (String, [String: Any]) -> Void
    private let launchTrace: @MainActor (String, [String: Any]) -> Void

    /// `queueStart`, `queueCancel` and `stopAcrossProcesses` reach the process that owns the
    /// recording; each receives the source to record.
    public init(
        names: ActionNames,
        permissionFlow: RecordingIntentPermissionFlow,
        busy: any Error,
        permissionDenied: any Error,
        snapshot: @escaping @MainActor () -> DictationSnapshot?,
        ownerLease: @escaping @MainActor () -> AppGroupOwnerLease?,
        ownerLeaseTTL: TimeInterval,
        queueStart: @escaping @MainActor (String) throws -> Void,
        queueCancel: @escaping @MainActor (String) throws -> Void,
        stopAcrossProcesses: @escaping @MainActor (String) async throws -> String,
        trace: @escaping @MainActor (String, [String: Any]) -> Void,
        launchTrace: @escaping @MainActor (String, [String: Any]) -> Void
    ) {
        self.names = names
        self.permissionFlow = permissionFlow
        self.busy = busy
        self.permissionDenied = permissionDenied
        self.snapshot = snapshot
        self.ownerLease = ownerLease
        self.ownerLeaseTTL = ownerLeaseTTL
        self.queueStart = queueStart
        self.queueCancel = queueCancel
        self.stopAcrossProcesses = stopAcrossProcesses
        self.trace = trace
        self.launchTrace = launchTrace
    }

    /// The recording's state across processes, counting this process's driver.
    public func state() -> RecordingControlState {
        let driver = RightKitRecordingBridge.driver
        let current = snapshot()
        return RecordingStateResolver.resolve(
            snapshot: current,
            ownerLease: ownerLease(),
            leaseTTL: ownerLeaseTTL,
            localIsRecording: driver?.isRecording == true,
            localSessionID: current?.sessionID
        )
    }

    /// ``state()`` for a shortcut that asks for it, recorded.
    public func queriedState() -> RecordingControlState {
        let current = state()
        trace("shortcut_recording_state_returned", [
            "is_recording": current.isRecording,
            "state": String(describing: current),
        ])
        return current
    }

    public func traceFailure(_ intent: String, error: any Error) {
        let nsError = error as NSError
        trace("app_intent_failed", [
            "intent": intent,
            "error_type": String(reflecting: type(of: error)),
            "error_domain": nsError.domain,
            "error_code": nsError.code,
            "process": ProcessInfo.processInfo.processName,
        ])
    }

    /// Permission, then start here or queue it. A background start the system refuses is retried
    /// once in the foreground. `isBackground` is read again at the refusal.
    public func start(
        source: String,
        isBackground: @MainActor () -> Bool,
        continueForPermission: @MainActor () async throws -> Void,
        continueAfterRefusal: @MainActor (any Error) async throws -> Void
    ) async throws {
        let startedInBackground = isBackground()
        try await RecordingIntentActions.prepareStart(
            askForForeground: {
                try await permissionFlow.continueInForegroundIfNeeded(
                    isBackground: startedInBackground,
                    continueInForeground: continueForPermission
                )
            },
            ensurePermission: { try await ensurePermission() },
            stage: { launchTrace("intent_start_stage", ["stage": $0, "source": source]) }
        )
        try await RecordingIntentActions.dispatch(
            driver: RightKitRecordingBridge.driver,
            crossProcess: { try queueStart("intent") },
            willUseDriver: { willUseDriver(names.start) },
            perform: { driver in
                try await RecordingIntentActions.startFromIntent(
                    source: source,
                    start: { try await driver.start(source: $0) },
                    isBackground: isBackground,
                    mayContinue: { RightKitRecordingBridge.continuesInForegroundAfterStartFailure?($0) == true },
                    willContinue: { source, error in
                        trace("record_foreground_continuation_requested", [
                            "source": source,
                            "error": String(describing: error),
                            "error_code": (error as NSError).code,
                        ])
                    },
                    continueInForeground: continueAfterRefusal
                )
            }
        )
    }

    public func cancel() async throws {
        try await RecordingIntentActions.dispatch(
            driver: RightKitRecordingBridge.driver,
            crossProcess: { try queueCancel("intent") },
            willUseDriver: { willUseDriver(names.cancel) },
            perform: { try await $0.cancel(source: "cancel_intent") }
        )
    }

    /// Returns the transcript of the stopped recording, wherever it was running.
    public func stop() async throws -> String {
        let current = state()
        let driver = RightKitRecordingBridge.driver
        let result = try await RecordingIntentActions.stop(
            route: RecordingStopRoute.stop(
                isBusy: current.isBusy,
                isRecording: current.isRecording,
                driverIsRecording: driver?.isRecording
            ),
            driver: driver,
            source: "stop_intent",
            busy: busy,
            crossProcess: stopAcrossProcesses
        )
        switch result {
        case let .driver(transcript):
            traceOutput("stop", transcript)
            return transcript
        case let .crossProcess(transcript):
            traceQueuedStop("stop_intent")
            return transcript
        }
    }

    public func cancelAfterIntentCancellation() async {
        await RecordingIntentActions.cancelAfterIntentCancellation(
            driver: RightKitRecordingBridge.driver,
            source: "stop_intent_cancelled",
            crossProcess: queueCancel
        )
    }

    /// Stops an active recording and returns its transcript, or runs `start` and returns "".
    public func toggle(start: @MainActor () async throws -> Void) async throws -> String {
        launchTrace("app_shortcut_invoked", ["action": names.toggle])
        let current = state()
        launchTrace("toggle_intent_decided", [
            "action": current.isRecording ? names.stopAndCopy : names.start,
            "state": String(describing: current),
        ])
        let driver = RightKitRecordingBridge.driver
        let result = try await RecordingIntentActions.toggle(
            isBusy: current.isBusy,
            isRecording: current.isRecording,
            driver: driver,
            driverIsRecording: driver?.isRecording,
            source: "toggle_intent",
            busy: busy,
            crossProcess: stopAcrossProcesses,
            start: start
        )
        switch result {
        case let .stoppedByDriver(transcript):
            traceOutput("toggle_stop", transcript)
            return transcript
        case let .stoppedAcrossProcesses(transcript):
            traceQueuedStop("toggle_intent")
            return transcript
        case .started:
            return ""
        }
    }

    private func ensurePermission() async throws {
        launchTrace("intent_permission_query_entered", [:])
        _ = RightKitMicrophonePermissionHandshake.status()
        launchTrace("intent_permission_query_returned", [:])
        try await permissionFlow.ensurePermission(
            foregroundContinuation: { RightKitRecordingBridge.foregroundContinuation?() },
            denied: permissionDenied
        )
    }

    private func willUseDriver(_ action: String) {
        launchTrace("intent_dispatch_driver_entered", ["action": action])
    }

    private func traceOutput(_ action: String, _ transcript: String) {
        trace("shortcut_output_returned", ["action": action, "chars": transcript.count])
    }

    private func traceQueuedStop(_ source: String) {
        trace("dictation_stop_requested", ["source": source, "via": "command_queue"])
    }
}

#if os(iOS)
extension RecordingIntentRunner {
    /// ``start(source:isBackground:continueForPermission:continueAfterRefusal:)`` run from `intent`,
    /// which is brought to the foreground with the host's dialogs. Before iOS 26 there is no
    /// foreground continuation, so nothing is asked.
    public func start(
        source: String,
        from intent: some AppIntent,
        permissionDialog: IntentDialog,
        refusalDialog: IntentDialog
    ) async throws {
        try await start(
            source: source,
            isBackground: {
                guard #available(iOS 26.0, *) else { return false }
                return intent.systemContext.currentMode == .background
            },
            continueForPermission: {
                if #available(iOS 26.0, *) {
                    try await intent.continueInForeground(permissionDialog, alwaysConfirm: false)
                }
            },
            continueAfterRefusal: { _ in
                if #available(iOS 26.0, *) {
                    try await intent.continueInForeground(refusalDialog, alwaysConfirm: false)
                }
            }
        )
    }
}
#endif
