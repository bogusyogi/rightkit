/// Why a required Live Activity could not be shown, for the host to word.
public enum LiveActivityUnavailableReason: String, Sendable {
    case disabled, denied, visibility, limit, unsupported, unavailable
}

#if canImport(ActivityKit) && os(iOS)
@preconcurrency import ActivityKit
import Foundation

/// The parts of a host's recording `ContentState` the controller reads and writes. The stored
/// Codable shape stays the host's.
public protocol RecordingActivityContentState: Codable, Hashable, Sendable {
    init(status: String, startedAt: Date, recordingPhase: RecordingActivityPhase, preview: String?)
    var status: String { get set }
    var startedAt: Date { get }
    var recordingPhase: RecordingActivityPhase { get set }
    var transcriptPreview: String? { get }
    var resultPresentedAt: Date? { get set }
    /// Set on the state that warns the recording is about to reach its limit. Views test this flag,
    /// not the status text. A host that stores it must keep older stored states decodable.
    var isLimitWarning: Bool { get set }
}

public extension RecordingActivityContentState {
    var isLimitWarning: Bool {
        get { false }
        set {}
    }
}

/// A state that stores the limit warning as an optional: absent unless set, so a state saved before the
/// flag existed decodes, and encodes back unchanged.
public protocol RecordingActivityLimitWarningStoring: RecordingActivityContentState {
    var limitWarning: Bool? { get set }
}

public extension RecordingActivityLimitWarningStoring {
    var isLimitWarning: Bool {
        get { limitWarning == true }
        set { limitWarning = newValue ? true : nil }
    }
}

public protocol RecordingActivityDescribing: ActivityAttributes where ContentState: RecordingActivityContentState {
    init(recordingSessionID: String)
    var sessionID: String { get }
}

/// What cross-process state says about the recording currently being worked on.
public struct RecordingWorkSnapshot: Sendable {
    public var sessionID: String?
    public var isActiveWork: Bool
    public var updatedAt: Date
    public init(sessionID: String?, isActiveWork: Bool, updatedAt: Date) {
        self.sessionID = sessionID
        self.isActiveWork = isActiveWork
        self.updatedAt = updatedAt
    }
}

public struct RecordingActivityConfiguration: Sendable {
    public var maximumDuration: TimeInterval
    public var alertTitle: String
    public var alertSoundName: String
    public var copiedStatus: String
    public var staleGrace: TimeInterval = 30
    public var resultDwell: TimeInterval = 2
    public var lockScreenRetention: TimeInterval = 30
    /// How recently active work must have been written for orphan cleanup to spare its activity.
    public var activeSnapshotAge: TimeInterval = 10

    public init(maximumDuration: TimeInterval, alertTitle: String, alertSoundName: String, copiedStatus: String) {
        self.maximumDuration = maximumDuration
        self.alertTitle = alertTitle
        self.alertSoundName = alertSoundName
        self.copiedStatus = copiedStatus
    }
}

/// Host services. `UIApplication` and background assertions stay with the host so this target
/// remains safe to link into app extensions.
public struct RecordingActivityHooks {
    public var trace: @MainActor (String, [String: Any]) -> Void
    public var mark: @MainActor (String, String?) -> Void
    public var isAppActive: @MainActor () -> Bool
    public var runInBackground: @MainActor (String, @escaping @MainActor @Sendable () async -> Void) -> Void
    public var workSnapshot: @MainActor () -> RecordingWorkSnapshot?

    public init(
        trace: @escaping @MainActor (String, [String: Any]) -> Void,
        mark: @escaping @MainActor (String, String?) -> Void,
        isAppActive: @escaping @MainActor () -> Bool,
        runInBackground: @escaping @MainActor (String, @escaping @MainActor @Sendable () async -> Void) -> Void,
        workSnapshot: @escaping @MainActor () -> RecordingWorkSnapshot?
    ) {
        self.trace = trace
        self.mark = mark
        self.isAppActive = isAppActive
        self.runInBackground = runInBackground
        self.workSnapshot = workSnapshot
    }
}

/// The one Live Activity that follows a recording from start to result.
@MainActor
public final class RecordingActivityController<Attributes: RecordingActivityDescribing & Sendable>
where Attributes.ContentState: Sendable {
    public typealias StartError = LiveActivityStartError

    public let configuration: RecordingActivityConfiguration
    private let hooks: RecordingActivityHooks
    private let activityHost = LiveActivityHost<Attributes>()
    private var startedAt = Date()
    private var lastEmittedStatus = ""
    private var lastEmittedPhase: RecordingActivityPhase = .ready
    private var sessionID: String?
    private var lifecycleGeneration: UInt64 = 0
    private var shortcutCopiedSessionID: String?
    private var startingSessionID: String?
    private var stateMachine = ActivityLifecycle(rules: RecordingActivityPhase.lifecycleRules)

    private var activity: Activity<Attributes>? { activityHost.activity }

    public init(configuration: RecordingActivityConfiguration, hooks: RecordingActivityHooks) {
        self.configuration = configuration
        self.hooks = hooks
    }

    public func start(status: String, sessionID requestedSessionID: String? = nil) async throws {
        guard !Task.isCancelled else { throw StartError.superseded }
        lifecycleGeneration &+= 1
        let activitiesEnabled = ActivityAuthorizationInfo().areActivitiesEnabled
        hooks.trace("live_activity_start_requested", [
            "activities_enabled": activitiesEnabled,
            "session_id": requestedSessionID ?? "",
        ])
        guard activitiesEnabled else {
            hooks.trace("live_activity_start_blocked_disabled", [
                "session_id": requestedSessionID ?? ""
            ])
            throw StartError.disabled
        }
        let newSessionID = requestedSessionID ?? UUID().uuidString
        startingSessionID = newSessionID
        defer {
            if startingSessionID == newSessionID { startingSessionID = nil }
        }
        guard stateMachine.phase == .idle || stateMachine.isTerminal else {
            hooks.trace("live_activity_start_blocked_state", [
                "session_id": newSessionID,
                "phase": String(describing: stateMachine.phase),
            ])
            throw StartError.stateBlocked
        }
        startedAt = Date()
        lastEmittedStatus = ""
        lastEmittedPhase = .ready
        sessionID = newSessionID
        shortcutCopiedSessionID = nil
        let attributes = Attributes(recordingSessionID: newSessionID)
        let state = Attributes.ContentState(status: status, startedAt: startedAt, recordingPhase: .recording, preview: nil)
        do {
            let outcome = try await activityHost.start(
                attributes: attributes,
                content: ActivityContent(state: state, staleDate: staleDate, relevanceScore: 100),
                isMatchingOrphan: { orphan in
                    orphan.attributes.sessionID == requestedSessionID
                }
            )
            if case .adopted = outcome, let adopted = activityHost.activity {
                let recoveredPhase = adopted.content.state.recordingPhase
                guard stateMachine.adopt(sessionID: newSessionID, phase: recoveredPhase) else {
                    await activityHost.end(nil, policy: .immediate)
                    throw StartError.stateBlocked
                }
                startedAt = adopted.content.state.startedAt
                lastEmittedStatus = adopted.content.state.status
                lastEmittedPhase = adopted.content.state.recordingPhase
                hooks.trace("live_activity_orphan_adopted", [
                    "session_id": newSessionID,
                    "phase": String(describing: recoveredPhase),
                ])
                hooks.trace("live_activity_started", [
                    "session_id": newSessionID,
                    "phase": adopted.content.state.recordingPhase.rawValue,
                    "activity_id": adopted.id,
                    "activity_state": String(describing: adopted.activityState),
                    "activities_count": Activity<Attributes>.activities.count,
                    "adopted": true,
                ])
                observeStateChanges(for: adopted, sessionID: newSessionID)
                return
            } else {
                guard stateMachine.begin(sessionID: newSessionID) else {
                    await activityHost.end(nil, policy: .immediate)
                    throw StartError.stateBlocked
                }
            }
            lastEmittedStatus = status
            lastEmittedPhase = .recording
            hooks.trace("live_activity_started", [
                "session_id": newSessionID,
                "phase": RecordingActivityPhase.recording.rawValue,
                "activity_id": activity?.id ?? "",
                "activity_state": String(describing: activity?.activityState),
                "activities_count": Activity<Attributes>.activities.count,
            ])
            observeStateChanges(for: activity, sessionID: newSessionID)
            return
        } catch {
            let ownsStartState = (startingSessionID ?? sessionID) == newSessionID
            if ownsStartState {
                if activityHost.activity?.attributes.sessionID == newSessionID {
                    await activityHost.end(nil, policy: .immediate)
                }
                sessionID = nil
                stateMachine.reset()
            }
            hooks.trace("live_activity_start_failed", [
                "error": String(describing: error),
                "session_id": newSessionID,
            ])
            if let liveActivityError = error as? LiveActivityStartError {
                throw liveActivityError
            }
            if let authorizationError = error as? ActivityAuthorizationError {
                throw StartError.authorization(authorizationError)
            }
            let nsError = error as NSError
            throw StartError.requestFailed(
                domain: nsError.domain,
                code: nsError.code,
                description: error.localizedDescription
            )
        }
    }

    public func update(
        status: String,
        micLevel _: Double,
        phase: RecordingActivityPhase = .recording,
        alertConfiguration: AlertConfiguration? = nil,
        limitWarning: Bool = false
    ) async {
        guard activity != nil else { return }
        guard stateMachine.transition(to: phase, sessionID: sessionID) else {
            hooks.trace("live_activity_update_rejected", [
                "session_id": sessionID ?? "",
                "phase": phase.rawValue,
            ])
            return
        }
        guard status != lastEmittedStatus || phase != lastEmittedPhase else { return }
        lastEmittedStatus = status
        lastEmittedPhase = phase
        var state = Attributes.ContentState(status: status, startedAt: startedAt, recordingPhase: phase, preview: nil)
        state.isLimitWarning = limitWarning
        await activityHost.update(
            ActivityContent(state: state, staleDate: staleDate, relevanceScore: 100),
            alert: alertConfiguration
        )
        hooks.trace("live_activity_updated", [
            "session_id": sessionID ?? "",
            "phase": phase.rawValue,
            "recording_ms": Int(Date().timeIntervalSince(startedAt) * 1000),
        ])
    }

    /// Warns, with an alert, that the recording is about to reach its limit.
    public func warnLimit(status: String) async {
        await update(
            status: status,
            micLevel: 0,
            phase: .recording,
            alertConfiguration: AlertConfiguration(
                title: "\(configuration.alertTitle)", body: "\(status)", sound: .default),
            limitWarning: true
        )
    }

    public func end(
        status: String,
        phase: RecordingActivityPhase = .copied,
        dismissalDelay: TimeInterval = 4.0,
        expectedSessionID: String? = nil,
        transcriptPreview: String? = nil
    ) async {
        if let expectedSessionID {
            guard (startingSessionID ?? sessionID) == expectedSessionID else { return }
        }
        let endGeneration = activityHost.startToken()
        lifecycleGeneration &+= 1
        guard let activity else { return }
        guard expectedSessionID == nil || sessionID == expectedSessionID else { return }
        let endedSessionID = sessionID
        let endedActivityID = activity.id
        let endedStartedAt = startedAt
        if !stateMachine.transition(to: phase, sessionID: sessionID) {
            stateMachine.reset()
        }
        let state = Attributes.ContentState(
            status: status,
            startedAt: startedAt,
            recordingPhase: phase,
            preview: RecordingResultPreview.text(transcriptPreview)
        )
        let content = ActivityContent(state: state, staleDate: nil, relevanceScore: 100)
        if dismissalDelay > 0 {
            hooks.runInBackground("recording-result-presentation") { [self] in
                guard isCurrentEnd(generation: endGeneration, sessionID: endedSessionID, activityID: endedActivityID) else { return }
                var alertedState = state
                alertedState.resultPresentedAt = Date()
                var alertedContent = ActivityContent(state: alertedState, staleDate: nil, relevanceScore: 100)
                hooks.mark("alert_requested", endedSessionID)
                await presentResult(alertedContent, status: alertedState.status)
                hooks.mark("alert_sent", endedSessionID)
                guard isCurrentEnd(generation: endGeneration, sessionID: endedSessionID, activityID: endedActivityID) else { return }
                hooks.trace("live_activity_result_presented", [
                    "session_id": endedSessionID ?? "",
                    "phase": alertedState.recordingPhase.rawValue,
                    "preview_chars": state.transcriptPreview?.count ?? 0,
                ])
                let deadline = Date().addingTimeInterval(min(dismissalDelay, configuration.resultDwell))
                while Date() < deadline, !isShortcutCopied(endedSessionID) {
                    try? await Task.sleep(for: .milliseconds(250))
                    guard isCurrentEnd(generation: endGeneration, sessionID: endedSessionID, activityID: endedActivityID) else { return }
                }
                if phase == .ready, isShortcutCopied(endedSessionID) {
                    alertedState.recordingPhase = .copied
                    alertedState.status = configuration.copiedStatus
                    alertedContent = ActivityContent(state: alertedState, staleDate: nil, relevanceScore: 100)
                    await activityHost.update(alertedContent)
                    guard isCurrentEnd(generation: endGeneration, sessionID: endedSessionID, activityID: endedActivityID) else { return }
                }
                await finishEnd(activity: activity, content: alertedContent, generation: endGeneration, sessionID: endedSessionID, startedAt: endedStartedAt, phase: alertedState.recordingPhase, retainLockScreen: true)
            }
            return
        }
        await finishEnd(activity: activity, content: content, generation: endGeneration, sessionID: endedSessionID, startedAt: endedStartedAt, phase: phase, retainLockScreen: false)
    }

    public func confirmShortcutCopy(sessionID expectedSessionID: String, transcript: String) async -> Bool {
        guard sessionID == expectedSessionID,
              let activity,
              activity.attributes.sessionID == expectedSessionID,
              activity.content.state.recordingPhase == .ready,
              !transcript.isEmpty,
              activity.content.state.transcriptPreview == RecordingResultPreview.text(transcript) else { return false }
        shortcutCopiedSessionID = expectedSessionID
        var state = activity.content.state
        state.recordingPhase = .copied
        state.status = configuration.copiedStatus
        await activityHost.update(ActivityContent(state: state, staleDate: nil, relevanceScore: 100))
        hooks.trace("shortcut_clipboard_confirmed", [
            "session_id": expectedSessionID, "chars": transcript.count,
        ])
        return true
    }

    private func presentResult(_ content: ActivityContent<Attributes.ContentState>, status: String) async {
        if hooks.isAppActive() {
            await activityHost.update(content)
            return
        }
        await activityHost.update(content, alert: AlertConfiguration(
            title: "\(configuration.alertTitle)",
            body: "\(status)",
            sound: .named(configuration.alertSoundName)
        ))
    }

    private func isShortcutCopied(_ endedSessionID: String?) -> Bool {
        guard let endedSessionID else { return false }
        return shortcutCopiedSessionID == endedSessionID
    }

    private func isCurrentEnd(generation: UInt64, sessionID endedSessionID: String?, activityID: String) -> Bool {
        activityHost.isCurrent(generation) && sessionID == endedSessionID && activity?.id == activityID
    }

    private func finishEnd(activity: Activity<Attributes>, content: ActivityContent<Attributes.ContentState>, generation endGeneration: UInt64, sessionID endedSessionID: String?, startedAt endedStartedAt: Date, phase: RecordingActivityPhase, retainLockScreen: Bool) async {
        let endedActivityID = activity.id
        guard activityHost.isCurrent(endGeneration),
              sessionID == endedSessionID,
              self.activity?.id == endedActivityID else { return }
        await activityHost.end(content, policy: retainLockScreen ? .after(Date().addingTimeInterval(configuration.lockScreenRetention)) : .immediate)
        guard sessionID == endedSessionID,
              self.activity == nil || self.activity?.id == endedActivityID else {
            hooks.trace("live_activity_end_skipped_stale", [
                "ended_session_id": endedSessionID ?? "",
                "current_session_id": sessionID ?? "",
                "ended_activity_id": endedActivityID,
                "current_activity_id": self.activity?.id ?? "",
            ])
            return
        }
        sessionID = nil
        stateMachine.reset()
        lastEmittedStatus = ""
        lastEmittedPhase = .ready
        hooks.trace("live_activity_ended", [
            "session_id": endedSessionID ?? "",
            "phase": phase.rawValue,
            "recording_ms": Int(Date().timeIntervalSince(endedStartedAt) * 1000),
        ])
    }

    private func observeStateChanges(for activity: Activity<Attributes>?, sessionID: String) {
        guard let activity else { return }
        Task {
            for await state in activity.activityStateUpdates {
                hooks.trace("live_activity_state_changed", [
                    "session_id": sessionID,
                    "activity_id": activity.id,
                    "activity_state": String(describing: state),
                ])
            }
        }
    }

    public func endAnyOrphan() async {
        let cleanupGeneration = lifecycleGeneration
        let cleanupSessionID = sessionID
        let cleanupActivityID = activity?.id
        let snapshot = hooks.workSnapshot()
        let activeSessionID: String? = if let snapshot,
            snapshot.isActiveWork,
            Date().timeIntervalSince(snapshot.updatedAt) < configuration.activeSnapshotAge {
            snapshot.sessionID
        } else {
            nil
        }
        for activity in Activity<Attributes>.activities {
            if let activeSessionID, activity.attributes.sessionID == activeSessionID {
                continue
            }
            if activity.id == self.activity?.id {
                await activityHost.end(nil, policy: .immediate)
            } else {
                await activity.end(
                    ActivityContent(state: activity.content.state, staleDate: nil),
                    dismissalPolicy: .immediate
                )
            }
        }
        if activeSessionID != nil {
            hooks.trace("live_activity_orphan_cleanup_preserved_active", [
                "session_id": activeSessionID ?? "",
            ])
            return
        }
        guard lifecycleGeneration == cleanupGeneration,
              sessionID == cleanupSessionID,
              activity == nil || activity?.id == cleanupActivityID else { return }
        sessionID = nil
        stateMachine.reset()
    }

    private var staleDate: Date {
        startedAt
            .addingTimeInterval(configuration.maximumDuration)
            .addingTimeInterval(configuration.staleGrace)
    }
}

public extension LiveActivityStartError {
    var unavailableReason: LiveActivityUnavailableReason {
        switch self {
        case .disabled: return .disabled
        case .authorization(let error):
            switch error {
            case .denied: return .denied
            case .visibility: return .visibility
            case .globalMaximumExceeded, .targetMaximumExceeded: return .limit
            case .unsupported, .unsupportedTarget, .unentitled: return .unsupported
            default: return .unavailable
            }
        case .stateBlocked, .superseded, .requestFailed: return .unavailable
        }
    }
}
#endif
