import RightKitAppleCredentials
import RightKitLicense

/// The Pro bridge token in the synchronized Keychain, readable and writable only while sync is on.
public struct SyncedProBridgeTokenStore: ProBridgeTokenStoring {
    private let reconciler: SyncedCredentialReconciler
    private let account: String

    public init(reconciler: SyncedCredentialReconciler, account: String) {
        self.reconciler = reconciler
        self.account = account
    }

    public var isSyncEnabled: Bool { reconciler.isSyncEnabled }

    public func read() -> String? { reconciler.readWhenSyncEnabled(account) }

    public func write(_ token: String) throws {
        if case let .failure(error) = reconciler.writeSynced(token, account: account) { throw error }
    }

    /// Removes the synchronized and device copies; throws when one may still be stored.
    public func delete() throws {
        if case let .failure(error) = reconciler.removeCopies(account) { throw error }
    }
}
