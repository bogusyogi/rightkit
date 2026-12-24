import Foundation
import Security

/// Where a suite app keeps its synced credentials. Every name is stored data.
public struct SuiteCredentialStoreConfiguration: Sendable {
    public var service: String
    public var accessGroup: String?
    public var syncEnabledDefaultsKey: String
    public var syncConsentMarker: String
    public var migrationDefaultsKey: String
    /// The host's sentence for a Keychain status the system has no text for.
    public var keychainFallback: @Sendable (OSStatus) -> String

    public init(
        service: String,
        accessGroup: String?,
        syncEnabledDefaultsKey: String,
        syncConsentMarker: String,
        migrationDefaultsKey: String,
        keychainFallback: @escaping @Sendable (OSStatus) -> String
    ) {
        self.service = service
        self.accessGroup = accessGroup
        self.syncEnabledDefaultsKey = syncEnabledDefaultsKey
        self.syncConsentMarker = syncConsentMarker
        self.migrationDefaultsKey = migrationDefaultsKey
        self.keychainFallback = keychainFallback
    }
}

/// A suite app's credentials, keyed by ``SuiteCredentialAccount`` and read and written through
/// ``SyncedCredentialReconciler``. A Keychain status is thrown as ``KeychainStatusError``.
public struct SuiteCredentialStore {
    private let reconciler: SyncedCredentialReconciler
    private let migrationMarker: CredentialMigrationMarker
    private let keychainFallback: @Sendable (OSStatus) -> String

    public init(configuration: SuiteCredentialStoreConfiguration, defaults: UserDefaults = .standard) {
        self.init(configuration: configuration, defaults: defaults, backend: nil)
    }

    /// `backend` nil means the Keychain; tests pass an in-memory one.
    init(configuration: SuiteCredentialStoreConfiguration, defaults: UserDefaults, backend: AppleCredentialBackend?) {
        reconciler = SyncedCredentialReconciler(
            store: AppleCredentialStore(
                service: configuration.service, accessGroup: configuration.accessGroup, backend: backend),
            defaults: defaults,
            enabledDefaultsKey: configuration.syncEnabledDefaultsKey,
            consent: (account: SuiteCredentialAccount.syncConsent.rawValue, marker: configuration.syncConsentMarker),
            deletionRecordBackend: backend
        )
        migrationMarker = CredentialMigrationMarker(defaults: defaults, key: configuration.migrationDefaultsKey)
        keychainFallback = configuration.keychainFallback
    }

    private func keychainError(_ status: OSStatus) -> Error {
        KeychainStatusError(status, fallback: keychainFallback(status))
    }

    public var isSyncEnabled: Bool { reconciler.isSyncEnabled }

    @discardableResult
    public func setSyncEnabled(
        _ enabled: Bool,
        accounts: [SuiteCredentialAccount]
    ) -> [SuiteCredentialAccount: CredentialSyncOutcome] {
        reconciler.setSyncEnabled(enabled, accounts: accounts, name: \.rawValue)
    }

    public func read(_ account: SuiteCredentialAccount) -> String? {
        reconciler.read(account.rawValue)
    }

    /// Nil only when nothing is stored; throws when a value may be there but cannot be read.
    public func readOrFail(_ account: SuiteCredentialAccount) throws -> String? {
        try reconciler.readResult(account.rawValue).get()
    }

    public func write(_ value: String, for account: SuiteCredentialAccount) throws {
        try reconciler.save(value, account: account.rawValue, keychainError: keychainError)
    }

    public func removeEverywhere(_ account: SuiteCredentialAccount) throws {
        try reconciler.removeEverywhere(account.rawValue, keychainError: keychainError)
    }

    public func migrateLegacyItem(
        service legacyService: String,
        account legacyAccount: String,
        into account: SuiteCredentialAccount
    ) -> Bool {
        reconciler.migrateLegacyItem(service: legacyService, account: legacyAccount, into: account.rawValue)
    }

    public func hasCompletedMigration() -> Bool {
        migrationMarker.isComplete
    }

    public func markMigrationComplete() {
        migrationMarker.markComplete()
    }
}
