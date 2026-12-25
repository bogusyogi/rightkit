import Foundation
import RightKitAppleCredentials
import Security

/// Decides whether a credential lives in the *synchronizable* iCloud Keychain or in a device-only item.
///
/// **Synchronized** (`SyncedCredentialAccount`): `sync.consent`, a historical account marker with no user
/// data that never opts a fresh device in, and `pro.bridge`, an opaque backend-issued continuity token.
///
/// **Never synchronized**: raw license key, StoreKit JWS, device id, activation token, signed device
/// entitlement, license clock, database keys.
///
/// Turning sync OFF never deletes the iCloud copy: Apple propagates the deletion of a synchronizable item
/// to every other device. What this device still needs is copied into a device-only item instead.
/// See https://developer.apple.com/documentation/security/ksecattrsynchronizable
public enum SyncedCredentialAccount: Hashable {
    /// Versioned account-scoped Apple-sync opt-in marker. Not a credential.
    case syncConsent
    /// Opaque Pro continuity token. Not an entitlement.
    case proBridge

    public var rawValue: String {
        switch self {
        case .syncConsent:
            return "sync.consent"
        case .proBridge:
            return "pro.bridge"
        }
    }
}

public enum AppleSyncedCredentialError: LocalizedError {
    /// `message` is the app's sentence for a status macOS and iOS have no text for.
    case securityStatus(OSStatus, message: String)

    public var errorDescription: String? {
        switch self {
        case let .securityStatus(status, message):
            let detail = SecCopyErrorMessageString(status, nil) as String?
            return detail ?? message
        }
    }
}

/// The host's two accounts over ``SyncedCredentialReconciler``, which owns the sync and deletion rules.
public struct AppleSyncedCredentialStore {
    private let reconciler: SyncedCredentialReconciler
    private let keychainErrorMessage: @Sendable (OSStatus) -> String

    public init(
        configuration: IngestCredentialConfiguration,
        defaults: UserDefaults = .standard,
        service: String? = nil
    ) {
        self.init(configuration: configuration, defaults: defaults, service: service, backend: nil)
    }

    /// `backend` nil means the Keychain; tests pass an in-memory one. `service` is injectable so tests
    /// use an isolated service name and never touch real items.
    init(
        configuration: IngestCredentialConfiguration,
        defaults: UserDefaults,
        service: String?,
        backend: AppleCredentialBackend?
    ) {
        keychainErrorMessage = configuration.keychainErrorMessage
        reconciler = SyncedCredentialReconciler(
            store: AppleCredentialStore(
                service: service ?? configuration.service, accessGroup: configuration.accessGroup, backend: backend),
            defaults: defaults,
            enabledDefaultsKey: configuration.syncEnabledDefaultsKey,
            consent: (account: SyncedCredentialAccount.syncConsent.rawValue, marker: configuration.syncConsentMarker),
            deletionRecordBackend: backend
        )
    }

    // MARK: - Toggle state

    /// Fresh installs with no prior informed selection default OFF: no cloud
    /// write may happen before the user has explicitly opted in.
    public var isSyncEnabled: Bool { reconciler.isSyncEnabled }

    /// A synchronized consent marker is historical account state, not a local user choice, so it never
    /// turns sync on: the answer is always the current state.
    @discardableResult
    public func adoptAccountConsentIfNeeded() -> Bool { isSyncEnabled }

    /// Flips the single "Sync Pro across Apple devices" switch. See
    /// ``SyncedCredentialReconciler/setSyncEnabled(_:accounts:)``: turning it off leaves it on and
    /// reports `.unavailable` when a synced value could not be copied to this device.
    @discardableResult
    public func setSyncEnabled(
        _ enabled: Bool,
        accounts: [SyncedCredentialAccount]
    ) -> [SyncedCredentialAccount: CredentialSyncOutcome] {
        reconciler.setSyncEnabled(enabled, accounts: accounts, name: \.rawValue)
    }

    /// Reconciles one credential account for the ON transition.
    public func reconcile(_ account: SyncedCredentialAccount) -> CredentialSyncOutcome {
        reconciler.reconcile(account.rawValue)
    }

    // MARK: - Reads and writes

    /// Reads the credential through the current sync policy: the synchronized
    /// copy when sync is on (falling back to a device-only value that has not
    /// been seeded yet), device-only when sync is off.
    public func read(_ account: SyncedCredentialAccount) -> String? {
        reconciler.read(account.rawValue)
    }

    /// Writes the credential through the current sync policy. Blank input removes it everywhere.
    public func write(_ value: String, for account: SyncedCredentialAccount) throws {
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            removeEverywhere(account)
            return
        }
        guard case let .failure(error) = reconciler.write(value, account: account.rawValue) else { return }
        if case let .keychainStatus(status) = error {
            throw AppleSyncedCredentialError.securityStatus(status, message: keychainErrorMessage(status))
        }
        throw error
    }

    /// The user explicitly deleted this credential. This is the only path
    /// allowed to remove the synchronized copy, because Apple propagates that
    /// deletion to their other devices.
    public func removeEverywhere(_ account: SyncedCredentialAccount) {
        guard case .failure = reconciler.write("", account: account.rawValue) else { return }
        // Nothing is reported here, so a deletion that could not be recorded still deletes what it can.
        _ = reconciler.store.delete(account.rawValue, scope: .synced)
        _ = reconciler.store.delete(account.rawValue, scope: .device)
    }

    /// Removes only this device's copy, leaving iCloud intact. Used when a
    /// device gives up its Pro seat.
    public func removeLocalOnly(_ account: SyncedCredentialAccount) {
        _ = reconciler.store.delete(account.rawValue, scope: .device)
    }
}
