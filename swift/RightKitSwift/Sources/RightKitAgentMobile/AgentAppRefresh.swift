// What an app refreshes when it launches, comes to the front and goes to the background, and in what order.
#if os(iOS) || os(macOS)
import RightKitCredentials

@MainActor
public struct AgentAppRefresh {
    private let loadLicense: @MainActor () -> Void
    private let adoptSyncConsent: @MainActor () -> Void
    private let checkForUpdate: @MainActor () async -> Void
    private let resolveEntitlement: @MainActor () async -> Void
    private let startSync: @MainActor () async -> Void
    private let requestSync: @MainActor () -> Void
    private let announceActive: @MainActor () -> Void
    private let announceBackground: @MainActor () -> Void
    private let lockGate: AppLockGate

    public init(
        lockGate: AppLockGate,
        loadLicense: @escaping @MainActor () -> Void,
        adoptSyncConsent: @escaping @MainActor () -> Void,
        checkForUpdate: @escaping @MainActor () async -> Void,
        resolveEntitlement: @escaping @MainActor () async -> Void,
        startSync: @escaping @MainActor () async -> Void,
        requestSync: @escaping @MainActor () -> Void,
        announceActive: @escaping @MainActor () -> Void,
        announceBackground: @escaping @MainActor () -> Void
    ) {
        self.lockGate = lockGate
        self.loadLicense = loadLicense
        self.adoptSyncConsent = adoptSyncConsent
        self.checkForUpdate = checkForUpdate
        self.resolveEntitlement = resolveEntitlement
        self.startSync = startSync
        self.requestSync = requestSync
        self.announceActive = announceActive
        self.announceBackground = announceBackground
    }

    public func launch() async {
        loadLicense()
        adoptSyncConsent()
        await checkForUpdate()
        await resolveEntitlement()
        await startSync()
    }

    /// The entitlement resolves on its own task so the lock gate is told at once.
    public func becameActive() {
        announceActive()
        let resolve = resolveEntitlement
        Task { await resolve() }
        requestSync()
        lockGate.didBecomeActive()
    }

    public func enteredBackground() {
        announceBackground()
        lockGate.didEnterBackground()
    }
}
#endif
