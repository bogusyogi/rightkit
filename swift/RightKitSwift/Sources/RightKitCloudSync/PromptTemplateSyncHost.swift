#if canImport(CloudKit)
import Foundation
import Observation

/// Status wording shown for prompt-template sync.
public struct PromptTemplateSyncLabels: Sendable {
    public var off: String
    public var signedOut: String
    public var synced: @Sendable (_ uploaded: Int, _ downloaded: Int) -> String

    public init(
        off: String = "Off",
        signedOut: String = "Sign in to iCloud to sync",
        synced: @escaping @Sendable (Int, Int) -> String = { "Synced: \($0) sent, \($1) received" }
    ) {
        self.off = off
        self.signedOut = signedOut
        self.synced = synced
    }
}

/// Owns the sync lifecycle for one ``PromptTemplateStore``: start, toggle, triggers, push and status text.
@MainActor
@Observable
public final class PromptTemplateSyncHost {
    public private(set) var statusText = ""
    public private(set) var lastTrigger: SyncTrigger?

    @ObservationIgnored private var coordinator: CloudSyncCoordinator?
    @ObservationIgnored private var triggers: CloudSyncTriggerSources?
    public let store: PromptTemplateStore
    public let configuration: PromptTemplateSyncConfiguration
    private let labels: PromptTemplateSyncLabels
    private let registerForRemoteNotifications: @Sendable () -> Void
    private let log: @MainActor (String) -> Void

    public init(
        store: PromptTemplateStore,
        configuration: PromptTemplateSyncConfiguration,
        labels: PromptTemplateSyncLabels = PromptTemplateSyncLabels(),
        registerForRemoteNotifications: @escaping @Sendable () -> Void = {},
        log: @escaping @MainActor (String) -> Void = { _ in }
    ) {
        self.store = store
        self.configuration = configuration
        self.labels = labels
        self.registerForRemoteNotifications = registerForRemoteNotifications
        self.log = log
    }

    /// The toggle reads on only while iCloud is usable.
    public nonisolated static func isOn(persisted: Bool) -> Bool {
        persisted && isICloudAvailable
    }

    /// ``isOn(persisted:)`` over the stored choice.
    public var isOn: Bool {
        Self.isOn(persisted: UserDefaults.standard.bool(forKey: configuration.enabledKey))
    }

    public nonisolated static var isICloudAvailable: Bool {
        FileManager.default.ubiquityIdentityToken != nil
    }

    public func start() async {
        guard UserDefaults.standard.bool(forKey: configuration.enabledKey) else {
            statusText = labels.off
            return
        }
        guard Self.isICloudAvailable else {
            statusText = labels.signedOut
            return
        }
        await build()
        guard let coordinator else { return }
        let result = await coordinator.request(.launch)
        apply(result, .launch)
    }

    private func build() async {
        guard coordinator == nil else { return }
        let owner = PromptTemplateCloudSync(
            store: store,
            transport: CloudKitSyncTransport(
                containerIdentifier: configuration.containerIdentifier,
                zoneName: configuration.zoneName,
                subscriptionID: configuration.subscriptionID
            ),
            configuration: configuration
        )
        let enabled = UserDefaultsSyncEnabledStore(key: configuration.enabledKey)
        let coordinator = CloudSyncCoordinator(runner: PromptTemplateCloudRunner(owner: owner), enabledStore: enabled)
        self.coordinator = coordinator
        let triggers = CloudSyncTriggerSources(
            coordinator: coordinator,
            registerForRemoteNotifications: registerForRemoteNotifications
        )
        self.triggers = triggers
        await triggers.install()
        store.onLocalChange = { [weak self] in self?.request(.localMutation) }
    }

    public func setEnabled(_ on: Bool) async {
        if on, !Self.isICloudAvailable {
            statusText = labels.signedOut
            return
        }
        if coordinator == nil {
            guard on else {
                UserDefaults.standard.set(false, forKey: configuration.enabledKey)
                statusText = labels.off
                return
            }
            await build()
        }
        guard let coordinator else { return }
        await coordinator.setEnabled(on)
        if on {
            // The coordinator starts a pass itself and offers no way to only wait for it, so this request,
            // made for the result, runs one more pass.
            apply(await coordinator.request(.enabled), .enabled)
        } else {
            statusText = labels.off
        }
    }

    public func request(_ trigger: SyncTrigger) {
        Task {
            let result = await coordinator?.request(trigger)
            apply(result, trigger)
        }
    }

    public func handlePush(userInfo: [AnyHashable: Any]) async -> BackgroundFetchOutcome {
        guard let coordinator else { return .noData }
        let push = configuration.push
        guard push.matches(userInfo: userInfo) else { return .noData }
        return await push.run(coordinator: coordinator)
    }

    private func apply(_ result: SyncResult?, _ trigger: SyncTrigger) {
        guard let result else { return }
        lastTrigger = trigger
        switch result.status {
        case .ready: statusText = labels.synced(result.uploaded, result.downloaded)
        case let .unavailable(message): statusText = message
        case .disabled: statusText = labels.off
        }
        log("prompt-template sync trigger=\(trigger.rawValue) \(statusText)")
    }
}
#endif
