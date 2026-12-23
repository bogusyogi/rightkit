import Foundation

public extension SyncedCredentialReconciler {
    /// ``write(_:account:)`` for a host's settings: blank input is ``removeEverywhere(_:keychainError:)``,
    /// and a Keychain status is thrown as the host's own error.
    func save(_ value: String, account: String, keychainError: (Int32) -> Error) throws {
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            try removeEverywhere(account, keychainError: keychainError)
            return
        }
        guard case let .failure(error) = write(value, account: account) else { return }
        if case let .keychainStatus(status) = error { throw keychainError(status) }
        throw error
    }

    /// Deletes both copies. With sync on, a failed deletion record or delete is thrown: the
    /// credential may still be stored or be brought back. With sync off nothing is reported, and a
    /// scope that cannot be deleted is left for the next removal.
    func removeEverywhere(_ account: String, keychainError: (Int32) -> Error) throws {
        let removed = write("", account: account)
        guard isSyncEnabled, case let .failure(error) = removed else { return }
        if case let .keychainStatus(status) = error { throw keychainError(status) }
        throw error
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

public extension Dictionary where Value == CredentialSyncOutcome {
    /// How many accounts hold different values on this device and in the synced store.
    var conflictCount: Int { values.filter { $0 == .conflict }.count }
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
