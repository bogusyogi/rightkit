import Combine
import RightKitAppleCredentials
import RightKitLicense

/// The Pro continuity actions behind a settings screen: the Apple-sync switch with its conflict count,
/// and a resolve after every licence or purchase action. The host supplies all wording.
@MainActor
public final class ProSyncModel: ObservableObject {
    /// Accounts whose device and iCloud values differed the last time sync was turned on; 0 once off.
    @Published public private(set) var conflictCount = 0

    private let store: AppleSyncedCredentialStore

    public init(store: AppleSyncedCredentialStore) {
        self.store = store
    }

    /// Turns sync on or off. Turning it on resolves at once, so a waiting bridge token is consumed now.
    public func setSyncEnabled(_ on: Bool, resolver: ProEntitlementResolver) {
        let outcomes = store.setSyncEnabled(on, accounts: [.proBridge])
        if on {
            Task { await resolver.resolve() }
            conflictCount = outcomes.values.filter { $0 == .conflict }.count
        } else {
            conflictCount = 0
        }
    }

    /// Runs a licence or purchase action, then resolves.
    public func perform(resolver: ProEntitlementResolver, _ action: @MainActor () async -> Void) async {
        await action()
        await resolver.resolve()
    }

    /// Activates a typed licence key. `activated` runs before the resolve, only when the licence now grants Pro.
    public func activate(
        key: String,
        license: LicenseController,
        resolver: ProEntitlementResolver,
        activated: @MainActor () -> Void
    ) async {
        await license.activateLease(LicenseKeyFormat.normalize(key))
        if license.isProWithinAllowedScopes { activated() }
        await resolver.resolve()
    }
}
