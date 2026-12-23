import Foundation

public extension SyncedCredentialReconciler {
    /// ``write(_:account:)`` for a host's settings: blank input removes the credential everywhere and
    /// reports no failure, and a Keychain status is thrown as the host's own error.
    func save(_ value: String, account: String, keychainError: (Int32) -> Error) throws {
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            removeEverywhere(account)
            return
        }
        guard case let .failure(error) = write(value, account: account) else { return }
        if case let .keychainStatus(status) = error { throw keychainError(status) }
        throw error
    }

    /// Deletes both copies. A scope that cannot be deleted is left for the next removal.
    func removeEverywhere(_ account: String) {
        _ = store.deleteEverywhere(account)
    }

    /// ``setSyncEnabled(_:accounts:)`` with outcomes keyed by the host's account values.
    @discardableResult
    func setSyncEnabled<Account: Hashable>(
        _ enabled: Bool, accounts: [Account], name: (Account) -> String
    ) -> [Account: CredentialSyncOutcome] {
        let outcomes = setSyncEnabled(enabled, accounts: accounts.map(name))
        return Dictionary(
            accounts.compactMap { account in outcomes[name(account)].map { (account, $0) } },
            uniquingKeysWith: { first, _ in first }
        )
    }
}

/// Whether a host's one-time legacy migration has run on this device.
public struct CredentialMigrationMarker {
    private let defaults: UserDefaults
    private let key: String

    public init(defaults: UserDefaults, key: String) {
        self.defaults = defaults
        self.key = key
    }

    public var isComplete: Bool { defaults.bool(forKey: key) }
    public func markComplete() { defaults.set(true, forKey: key) }
}
