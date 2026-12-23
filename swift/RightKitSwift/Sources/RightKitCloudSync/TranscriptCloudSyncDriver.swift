import Foundation

public extension SyncStatus {
    init(_ status: TranscriptCloudSyncStatus) {
        switch status {
        case .disabled: self = .disabled
        case let .unavailable(message): self = .unavailable(message)
        case .ready: self = .ready
        }
    }
}

public extension TranscriptCloudSyncStatus {
    init(_ status: SyncStatus) {
        switch status {
        case .disabled: self = .disabled
        case let .unavailable(message): self = .unavailable(message)
        case .ready: self = .ready
        }
    }
}

/// Runs the transcript library engine under ``CloudSyncCoordinator``. `didSync` runs after a pass
/// that left sync enabled, so the host can reload what it shows.
public struct TranscriptLibrarySyncRunner: CloudSyncRunning {
    private let engine: TranscriptLibraryCloudSync
    private let didSync: @Sendable () async -> Void

    public init(engine: TranscriptLibraryCloudSync, didSync: @escaping @Sendable () async -> Void) {
        self.engine = engine
        self.didSync = didSync
    }

    public func sync() async -> SyncResult {
        let pass = await engine.sync()
        guard await engine.isEnabled else { return .disabled }
        await didSync()
        return SyncResult(uploaded: pass.uploaded, downloaded: pass.downloaded, status: SyncStatus(pass.status))
    }

    public func retryDelayRemaining() async -> TimeInterval? { await engine.retryDelayRemaining() }
    public func accountDidChange() async { await engine.accountDidChange() }
    public func setEnabled(_ enabled: Bool) async { await engine.setEnabled(enabled) }
}

/// The one owner of transcript sync in an app: triggers, library mutations and silent pushes.
@MainActor
public final class TranscriptCloudSyncDriver {
    public nonisolated let push: CloudSyncPush
    private let coordinator: CloudSyncCoordinator
    private let triggers: CloudSyncTriggerSources
    private let mutationNotification: Notification.Name
    private var mutationObserver: NSObjectProtocol?
    private var installed = false

    public init(
        runner: any CloudSyncRunning,
        enabledStore: UserDefaultsSyncEnabledStore,
        messages: SyncMessages,
        push: CloudSyncPush,
        mutationNotification: Notification.Name,
        registerForRemoteNotifications: @escaping @Sendable () -> Void
    ) {
        let coordinator = CloudSyncCoordinator(runner: runner, enabledStore: enabledStore, messages: messages)
        self.coordinator = coordinator
        self.triggers = CloudSyncTriggerSources(
            coordinator: coordinator, registerForRemoteNotifications: registerForRemoteNotifications)
        self.push = push
        self.mutationNotification = mutationNotification
    }

    /// Starts observing. Later calls do nothing.
    public func install() {
        guard !installed else { return }
        installed = true
        mutationObserver = NotificationCenter.default.addObserver(
            forName: mutationNotification, object: nil, queue: nil
        ) { [weak self] _ in
            Task { @MainActor in
                _ = await self?.request(.localMutation)
            }
        }
        let triggers = triggers
        Task { await triggers.install() }
    }

    public func setEnabled(_ value: Bool) async {
        install()
        await coordinator.setEnabled(value)
    }

    @discardableResult
    public func request(_ trigger: SyncTrigger) async -> TranscriptCloudSyncResult {
        let result = await coordinator.request(trigger)
        return TranscriptCloudSyncResult(
            uploaded: result.uploaded, downloaded: result.downloaded,
            status: TranscriptCloudSyncStatus(result.status))
    }

    /// Handles a silent push and answers `completion` exactly once. A push that is not ours is
    /// answered at once with no data.
    public func handleRemoteNotification(
        _ userInfo: [AnyHashable: Any], completion: @escaping (BackgroundFetchOutcome) -> Void
    ) {
        guard push.matches(userInfo: userInfo) else {
            completion(.noData)
            return
        }
        let once = OnceOnlyCompletion(completion)
        let push = push
        let coordinator = coordinator
        Task { @MainActor in
            once.finish(await push.handle(userInfo: userInfo, coordinator: coordinator))
        }
    }
}
