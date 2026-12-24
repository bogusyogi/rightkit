import Foundation

/// Why the speech model is being warmed. The raw value is the telemetry source.
public enum DictationWarmReason: String, Sendable {
    case launch = "launch"
    case sceneActive = "scene_active"
    case resourcePressureCleared = "resource_pressure_cleared"
}

/// The host's work for each step. ``DictationLifecycleFlow`` decides which run and in what order.
public struct DictationLifecycleSteps<TranscriptID: Hashable> {
    public var recordHydrationDeferred: @MainActor () -> Void
    public var isOnboardingComplete: @MainActor () -> Bool
    /// Whether launch may run a queued shortcut.
    public var mayRunShortcutAtLaunch: @MainActor () -> Bool
    public var warm: @MainActor (DictationWarmReason) -> Void
    public var migrateDefaults: @MainActor () -> Void
    public var finishModelSetup: @MainActor () async -> Void
    public var consumePendingShare: @MainActor () -> Void
    public var recordSyncGate: @MainActor (_ enabled: Bool) -> Void
    public var isSyncEnabled: @MainActor () -> Bool
    public var syncTranscripts: @MainActor () async -> Void
    public var rehydrate: @MainActor () async -> Void
    public var transcriptIDs: @MainActor () -> [TranscriptID]
    public var refreshInsights: @MainActor () -> Void
    public var refreshDevices: @MainActor () -> Void
    public var prepareHaptics: @MainActor () -> Void
    public var presentRequestedScreen: @MainActor () -> Void
    public var runPendingShortcut: @MainActor () async -> Void
    public var refreshMicrophonePermission: @MainActor () -> Void
    /// Returns true when a review should be requested.
    public var recordReviewSuccess: @MainActor () -> Bool
    public var requestReview: @MainActor () -> Void
    /// Whether the home screen is up without finished setup, as in a test launch. A queued shortcut
    /// runs there too.
    public var isHomeForced: @MainActor () -> Bool

    public init(
        recordHydrationDeferred: @escaping @MainActor () -> Void,
        isOnboardingComplete: @escaping @MainActor () -> Bool,
        mayRunShortcutAtLaunch: @escaping @MainActor () -> Bool,
        warm: @escaping @MainActor (DictationWarmReason) -> Void,
        migrateDefaults: @escaping @MainActor () -> Void,
        finishModelSetup: @escaping @MainActor () async -> Void,
        consumePendingShare: @escaping @MainActor () -> Void,
        recordSyncGate: @escaping @MainActor (_ enabled: Bool) -> Void,
        isSyncEnabled: @escaping @MainActor () -> Bool,
        syncTranscripts: @escaping @MainActor () async -> Void,
        rehydrate: @escaping @MainActor () async -> Void,
        transcriptIDs: @escaping @MainActor () -> [TranscriptID],
        refreshInsights: @escaping @MainActor () -> Void,
        refreshDevices: @escaping @MainActor () -> Void,
        prepareHaptics: @escaping @MainActor () -> Void,
        presentRequestedScreen: @escaping @MainActor () -> Void,
        runPendingShortcut: @escaping @MainActor () async -> Void,
        refreshMicrophonePermission: @escaping @MainActor () -> Void,
        recordReviewSuccess: @escaping @MainActor () -> Bool,
        requestReview: @escaping @MainActor () -> Void,
        isHomeForced: @escaping @MainActor () -> Bool = { false }
    ) {
        self.recordHydrationDeferred = recordHydrationDeferred
        self.isOnboardingComplete = isOnboardingComplete
        self.mayRunShortcutAtLaunch = mayRunShortcutAtLaunch
        self.warm = warm
        self.migrateDefaults = migrateDefaults
        self.finishModelSetup = finishModelSetup
        self.consumePendingShare = consumePendingShare
        self.recordSyncGate = recordSyncGate
        self.isSyncEnabled = isSyncEnabled
        self.syncTranscripts = syncTranscripts
        self.rehydrate = rehydrate
        self.transcriptIDs = transcriptIDs
        self.refreshInsights = refreshInsights
        self.refreshDevices = refreshDevices
        self.prepareHaptics = prepareHaptics
        self.presentRequestedScreen = presentRequestedScreen
        self.runPendingShortcut = runPendingShortcut
        self.refreshMicrophonePermission = refreshMicrophonePermission
        self.recordReviewSuccess = recordReviewSuccess
        self.requestReview = requestReview
        self.isHomeForced = isHomeForced
    }
}

/// The order of a dictation app's foreground work.
@MainActor
public final class DictationLifecycleFlow<TranscriptID: Hashable> {
    public private(set) var isHydrated = false
    private var observedTranscriptIDs = Set<TranscriptID>()
    /// False until the history already on the device has been noted.
    private var hasBaseline = false

    public nonisolated init() {}

    /// Runs until it has completed once. A cancelled task still finishes the steps and counts.
    public func foregroundTask(
        isActive: Bool, reducedResources: Bool, steps: DictationLifecycleSteps<TranscriptID>
    ) async {
        guard isActive else {
            steps.recordHydrationDeferred()
            return
        }
        guard !isHydrated else { return }
        if !reducedResources { steps.warm(.launch) }
        steps.migrateDefaults()
        await steps.finishModelSetup()
        steps.consumePendingShare()
        steps.recordSyncGate(steps.isSyncEnabled())
        if steps.isSyncEnabled() { await steps.syncTranscripts() }
        await steps.rehydrate()
        if !reducedResources { steps.refreshInsights() }
        observedTranscriptIDs = Set(steps.transcriptIDs())
        hasBaseline = true
        steps.refreshDevices()
        steps.prepareHaptics()
        steps.presentRequestedScreen()
        if steps.mayRunShortcutAtLaunch() || steps.isHomeForced() { await steps.runPendingShortcut() }
        isHydrated = true
    }

    /// Asynchronous steps are started, not awaited.
    public func sceneChanged(
        isActive: Bool, reducedResources: Bool, steps: DictationLifecycleSteps<TranscriptID>
    ) {
        guard isActive else { return }
        if !reducedResources { steps.warm(.sceneActive) }
        Task { await steps.finishModelSetup() }
        steps.consumePendingShare()
        Task { await steps.rehydrate() }
        steps.refreshDevices()
        if steps.isSyncEnabled() {
            Task { await steps.syncTranscripts() }
        }
        if !reducedResources { steps.refreshInsights() }
        if steps.isOnboardingComplete() || steps.isHomeForced() {
            Task { await steps.runPendingShortcut() }
        }
        steps.refreshMicrophonePermission()
    }

    /// Each transcript not seen before counts as one success.
    public func transcriptsChanged(
        _ ids: [TranscriptID], reducedResources: Bool, steps: DictationLifecycleSteps<TranscriptID>
    ) {
        if !reducedResources { steps.refreshInsights() }
        guard hasBaseline else { return }
        let currentIDs = Set(ids)
        let completed = currentIDs.subtracting(observedTranscriptIDs)
        observedTranscriptIDs = currentIDs
        for _ in completed where steps.recordReviewSuccess() {
            steps.requestReview()
        }
    }

    public func onboardingChanged(isComplete: Bool, steps: DictationLifecycleSteps<TranscriptID>) {
        guard isComplete else { return }
        Task { await steps.runPendingShortcut() }
    }

    public func resourcePressureChanged(reducedResources: Bool, steps: DictationLifecycleSteps<TranscriptID>) {
        guard !reducedResources else { return }
        steps.warm(.resourcePressureCleared)
        steps.refreshInsights()
    }

    /// Dictation asked for a model: consume the request and, past onboarding, reopen it.
    public func modelRequirementChanged(
        needsModel: Bool,
        consume: () -> Void,
        isOnboardingComplete: () -> Bool,
        reopenOnboarding: () -> Void
    ) {
        guard needsModel else { return }
        consume()
        guard isOnboardingComplete() else { return }
        reopenOnboarding()
    }

    /// Reports the end of a download or validation; other phase changes are silent.
    public func modelPhaseChanged<Phase: Equatable>(
        from previous: Phase,
        to phase: Phase,
        downloading: Phase,
        validating: Phase,
        ready: Phase,
        failed: Phase,
        installed: () -> Void,
        installFailed: () -> Void
    ) {
        guard previous == downloading || previous == validating else { return }
        if phase == ready {
            installed()
        } else if phase == failed {
            installFailed()
        }
    }
}
