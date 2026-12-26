import CryptoKit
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

public struct AppleSyncedCredentialStore {
    private let defaults: UserDefaults
    private let syncEnabledDefaultsKey: String
    private let syncConsentMarker: String
    private let keychainErrorMessage: @Sendable (OSStatus) -> String
    /// Keychain service this instance reads and writes. Injectable so tests
    /// use an isolated service name and never touch real items.
    private let service: String
    private let backend: SecurityAppleCredentialBackend

    public init(
        configuration: IngestCredentialConfiguration,
        defaults: UserDefaults = .standard,
        service: String? = nil
    ) {
        self.defaults = defaults
        self.syncEnabledDefaultsKey = configuration.syncEnabledDefaultsKey
        self.syncConsentMarker = configuration.syncConsentMarker
        self.keychainErrorMessage = configuration.keychainErrorMessage
        self.service = service ?? configuration.service
        self.backend = SecurityAppleCredentialBackend(accessGroup: configuration.accessGroup)
    }

    // MARK: - Toggle state

    /// Fresh installs with no prior informed selection default OFF: no cloud
    /// write may happen before the user has explicitly opted in.
    public var isSyncEnabled: Bool {
        defaults.object(forKey: syncEnabledDefaultsKey) as? Bool ?? false
    }

    /// On a genuinely new device, adopt an existing account-scoped opt-in.
    /// A locally stored `false` is an explicit per-device disable and is never
    /// overwritten. This is the only automatic-enable path.
    @discardableResult
    public func adoptAccountConsentIfNeeded() -> Bool {
        guard defaults.object(forKey: syncEnabledDefaultsKey) == nil else {
            return isSyncEnabled
        }
        // A synchronized marker is historical account state, not a local
        // user choice. Read it only for compatibility; it may be stale and
        // must never silently turn sync on after local state is cleared.
        let markerMatches = read(.syncConsent, scope: .synchronized) == syncConsentMarker
        _ = markerMatches
        return false
    }

    /// Flips the single "Sync Pro across Apple devices" switch and performs the
    /// side effects that keep this device working either way.
    ///
    /// ON  → reconcile every account instead of blindly preferring iCloud:
    ///       remote-only adopts, local-only seeds iCloud, matching values are
    ///       a no-op, and differing values are left exactly as they are on
    ///       both sides and reported back as `.conflict` so the UI can make
    ///       the choice explicit.
    /// OFF → copy the values this device still needs into device-only items and
    ///       stop touching the synchronized copies. iCloud is left untouched.
    @discardableResult
    public func setSyncEnabled(
        _ enabled: Bool,
        accounts: [SyncedCredentialAccount]
    ) -> [SyncedCredentialAccount: CredentialSyncOutcome] {
        if enabled {
            defaults.set(true, forKey: syncEnabledDefaultsKey)
            // Publish consent independently from credentials. It is versioned,
            // contains no secret, and lets only devices with no prior local
            // choice join automatically.
            try? writeItem(syncConsentMarker, account: .syncConsent, scope: .synchronized)
            var outcomes: [SyncedCredentialAccount: CredentialSyncOutcome] = [:]
            for account in accounts {
                outcomes[account] = reconcile(account)
            }
            return outcomes
        } else {
            for account in accounts {
                if let value = read(account, scope: .synchronized) {
                    try? writeItem(value, account: account, scope: .deviceOnly)
                }
            }
            defaults.set(false, forKey: syncEnabledDefaultsKey)
            return [:]
        }
    }

    /// Reconciles one credential account for the ON transition. Never a
    /// "synchronized always wins": both values are compared, and a genuine
    /// difference is surfaced as `.conflict` with neither side overwritten.
    public func reconcile(_ account: SyncedCredentialAccount) -> CredentialSyncOutcome {
        let remote = read(account, scope: .synchronized)
        let local = read(account, scope: .deviceOnly)
        switch (remote, local) {
        case (nil, nil):
            return .unavailable
        case (.some, nil):
            return .adoptedRemote
        case let (nil, .some(localValue)):
            do {
                try writeItem(localValue, account: account, scope: .synchronized)
                return .seededRemote
            } catch {
                return .unavailable
            }
        case let (.some(remoteValue), .some(localValue)):
            if Self.version(of: remoteValue) == Self.version(of: localValue) {
                return .unchanged
            }
            return .conflict
        }
    }

    /// A content-derived version identifier used only to compare two copies
    /// of the same credential for equality. It is a one-way digest — never
    /// the value itself, and never logged.
    private static func version(of value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    // MARK: - Reads and writes

    /// Reads the credential through the current sync policy: the synchronized
    /// copy when sync is on (falling back to a device-only value that has not
    /// been seeded yet), device-only when sync is off.
    public func read(_ account: SyncedCredentialAccount) -> String? {
        if isSyncEnabled {
            return read(account, scope: .synchronized) ?? read(account, scope: .deviceOnly)
        }
        return read(account, scope: .deviceOnly)
    }

    /// Writes the credential through the current sync policy.
    public func write(_ value: String, for account: SyncedCredentialAccount) throws {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            try removeEverywhere(account)
            return
        }
        try writeItem(trimmed, account: account, scope: isSyncEnabled ? .synchronized : .deviceOnly)
    }

    /// The user explicitly deleted this credential. This is the only path
    /// allowed to remove the synchronized copy, because Apple propagates that
    /// deletion to their other devices. Throws when a copy may still be stored; with sync off, a
    /// synchronized copy counts only when it is found.
    public func removeEverywhere(_ account: SyncedCredentialAccount) throws {
        let synced = backend.delete(service: service, account: account.rawValue, scope: .synced)
        let device = backend.delete(service: service, account: account.rawValue, scope: .device)
        if case let .failure(error) = device { throw hostError(error) }
        guard case let .failure(error) = synced else { return }
        if !isSyncEnabled {
            guard case .success(true) = backend.exists(service: service, account: account.rawValue, scope: .synced) else { return }
        }
        throw hostError(error)
    }

    /// Removes only this device's copy, leaving iCloud intact. Used when a
    /// device gives up its Pro seat.
    public func removeLocalOnly(_ account: SyncedCredentialAccount) throws {
        if case let .failure(error) = backend.delete(service: service, account: account.rawValue, scope: .device) {
            throw hostError(error)
        }
    }

    // MARK: - Internals

    private enum Scope {
        case synchronized
        case deviceOnly

        var credentialScope: AppleCredentialScope {
            switch self {
            case .synchronized:
                return .synced
            case .deviceOnly:
                return .device
            }
        }
    }

    private func read(_ account: SyncedCredentialAccount, scope: Scope) -> String? {
        guard let data = try? backend.read(
            service: service,
            account: account.rawValue,
            scope: scope.credentialScope
        ).get() else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private func writeItem(_ value: String, account: SyncedCredentialAccount, scope: Scope) throws {
        switch backend.write(
            Data(value.utf8),
            service: service,
            account: account.rawValue,
            scope: scope.credentialScope
        ) {
        case .success:
            return
        case let .failure(error):
            throw hostError(error)
        }
    }

    private func hostError(_ error: AppleCredentialError) -> Error {
        guard case let .keychainStatus(status) = error else { return error }
        return AppleSyncedCredentialError.securityStatus(status, message: keychainErrorMessage(status))
    }
}
