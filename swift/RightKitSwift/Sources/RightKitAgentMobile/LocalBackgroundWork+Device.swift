#if !os(watchOS)
// Ties the device's background task owners to the agent's turn and Git sync rules.
#if os(iOS) && canImport(BackgroundTasks)
import Foundation
import RightKitCredentials
import RightKitFS
import RightKitGitHub
import RightKitSpeech

@available(iOS 26.0, *)
extension ContinuedProcessingSession: AgentContinuedProcessing {}

extension LocalBackgroundGitSyncHost {
    /// Syncs every local workspace with the stored GitHub token, scheduled by `scheduler` while enabled.
    public static func device(
        enabledKey: String,
        wifiOnlyKey: String,
        labels: LocalBackgroundGitSyncLabels,
        bridge: @escaping @Sendable () -> LocalRuntimeBridge,
        git: @escaping @Sendable () -> LocalGitService,
        secrets: @escaping @Sendable () -> SecretStore,
        workspaces: @escaping @MainActor @Sendable () -> LocalWorkspaceStore,
        scheduler: @escaping @MainActor @Sendable () -> BackgroundProcessingScheduler
    ) -> LocalBackgroundGitSyncHost {
        LocalBackgroundGitSyncHost(
            enabledKey: enabledKey,
            wifiOnlyKey: wifiOnlyKey,
            labels: labels,
            bridge: bridge,
            git: git,
            token: { GitHubAccountStore.storedAccessToken(secrets: secrets()) },
            workspaceRoots: {
                let store = workspaces()
                return store.workspaces.map { store.url(for: $0) }
            },
            schedule: { enabled, handler in
                let tasks = scheduler()
                tasks.syncHandler = handler
                if enabled {
                    tasks.scheduleNextSync()
                } else {
                    tasks.cancelPendingSync()
                }
            }
        )
    }
}
#endif
#endif
