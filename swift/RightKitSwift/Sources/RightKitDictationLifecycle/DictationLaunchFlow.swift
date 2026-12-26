import Foundation

/// The host's work at launch and on scene changes. ``DictationLaunchFlow`` decides the order.
public struct DictationLaunchSteps {
    public var recordDeferred: @MainActor () -> Void
    public var recordStarted: @MainActor () -> Void
    public var recordReady: @MainActor () -> Void
    public var isOnboardingComplete: @MainActor () -> Bool
    public var recoverInterruptedState: @MainActor () -> Void
    public var protectSharedStorage: @MainActor () -> Void
    public var consumePendingShare: @MainActor () -> Void
    public var consumeSharedCommands: @MainActor () async -> Void
    public var runPendingShortcut: @MainActor () async -> Void
    public var processPendingRecordings: @MainActor () async -> Void
    public var configureStore: @MainActor () async -> Void
    public var resolveEntitlement: @MainActor () async -> Void
    public var cancelModelWarm: @MainActor () -> Void
    public var retryPendingDeactivation: @MainActor () async -> Void
    public var syncForeground: @MainActor () async -> Void

    public init(
        recordDeferred: @escaping @MainActor () -> Void,
        recordStarted: @escaping @MainActor () -> Void,
        recordReady: @escaping @MainActor () -> Void,
        isOnboardingComplete: @escaping @MainActor () -> Bool,
        recoverInterruptedState: @escaping @MainActor () -> Void,
        protectSharedStorage: @escaping @MainActor () -> Void,
        consumePendingShare: @escaping @MainActor () -> Void,
        consumeSharedCommands: @escaping @MainActor () async -> Void,
        runPendingShortcut: @escaping @MainActor () async -> Void,
        processPendingRecordings: @escaping @MainActor () async -> Void,
        configureStore: @escaping @MainActor () async -> Void,
        resolveEntitlement: @escaping @MainActor () async -> Void,
        cancelModelWarm: @escaping @MainActor () -> Void,
        retryPendingDeactivation: @escaping @MainActor () async -> Void,
        syncForeground: @escaping @MainActor () async -> Void
    ) {
        self.recordDeferred = recordDeferred
        self.recordStarted = recordStarted
        self.recordReady = recordReady
        self.isOnboardingComplete = isOnboardingComplete
        self.recoverInterruptedState = recoverInterruptedState
        self.protectSharedStorage = protectSharedStorage
        self.consumePendingShare = consumePendingShare
        self.consumeSharedCommands = consumeSharedCommands
        self.runPendingShortcut = runPendingShortcut
        self.processPendingRecordings = processPendingRecordings
        self.configureStore = configureStore
        self.resolveEntitlement = resolveEntitlement
        self.cancelModelWarm = cancelModelWarm
        self.retryPendingDeactivation = retryPendingDeactivation
        self.syncForeground = syncForeground
    }
}

/// Launch and foreground order of a dictation app.
@MainActor
public final class DictationLaunchFlow {
    public private(set) var isPrepared = false

    public nonisolated init() {}

    /// Work another process queued: its recording commands first, then the pending shortcut. A host
    /// also runs this when that process signals it.
    public static func runQueuedWork(
        consumeSharedCommands: @MainActor () async -> Void,
        runPendingShortcut: @MainActor () async -> Void
    ) async {
        await consumeSharedCommands()
        await runPendingShortcut()
    }

    /// Before the app is active only queued commands run. Once active, preparation runs until it has
    /// completed once; a cancelled task still finishes it.
    public func foregroundTask(isActive: Bool, steps: DictationLaunchSteps) async {
        guard isActive else {
            steps.recordDeferred()
            if steps.isOnboardingComplete() {
                await Self.runQueuedWork(
                    consumeSharedCommands: steps.consumeSharedCommands,
                    runPendingShortcut: steps.runPendingShortcut
                )
            }
            return
        }
        guard !isPrepared else { return }
        steps.recordStarted()
        steps.recoverInterruptedState()
        steps.protectSharedStorage()
        steps.consumePendingShare()
        if steps.isOnboardingComplete() {
            await Self.runQueuedWork(
                consumeSharedCommands: steps.consumeSharedCommands,
                runPendingShortcut: steps.runPendingShortcut
            )
            await steps.processPendingRecordings()
        }
        isPrepared = true
        steps.recordReady()
        await steps.configureStore()
        await steps.resolveEntitlement()
    }

    public func sceneChanged(isActive: Bool, steps: DictationLaunchSteps) {
        guard isActive else {
            steps.cancelModelWarm()
            return
        }
        Task {
            await steps.retryPendingDeactivation()
            await steps.configureStore()
            await steps.resolveEntitlement()
        }
        Task { await steps.syncForeground() }
    }
}
