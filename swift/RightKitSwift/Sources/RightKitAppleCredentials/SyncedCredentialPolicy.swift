import CryptoKit
import Foundation

/// What happened when a credential account was reconciled while Apple sync was being turned on.
/// Nothing is overwritten just because it lives in iCloud.
public enum CredentialSyncOutcome: Equatable, Sendable {
    /// Only a remote copy existed; reads prefer the synchronized scope, so no write was needed.
    case adoptedRemote
    /// Only a local copy existed; it was pushed up so other devices find it.
    case seededRemote
    /// Both copies exist and carry the same value.
    case unchanged
    /// Both copies exist and differ, or the only copy is on this device and is the value recorded as
    /// deleted. Copies are preserved untouched; the UI must report an actionable conflict. The value
    /// itself is never logged.
    case conflict
    /// The synchronized copy held a deletion (a tombstone) and the local copy was erased. Produced by
    /// ``SyncedEnvelopeStore``; the plain-account reconciler never reports it.
    case erased
    /// An existing copy could not be read or understood; it is left untouched and nothing is written.
    case unreadable
    /// Neither copy exists, or the Keychain could not be written.
    case unavailable
}

/// The pure decision half of reconciliation, separated from storage so it is unit-testable and
/// shared by every suite app (ScrapeRight and HeardRight previously duplicated it).
public enum SyncedCredentialPolicy {
    public enum Decision: Equatable, Sendable {
        case nothing
        case adoptRemote
        /// Write this local value to the synchronized scope.
        case seedRemote(String)
        case unchanged
        case conflict
    }

    /// Never "synchronized always wins": both values are compared and a genuine difference is a
    /// conflict with neither side overwritten.
    public static func decide(remote: String?, local: String?) -> Decision {
        switch (remote, local) {
        case (nil, nil): return .nothing
        case (.some, nil): return .adoptRemote
        case let (nil, .some(value)): return .seedRemote(value)
        case let (.some(r), .some(l)): return digest(of: r) == digest(of: l) ? .unchanged : .conflict
        }
    }

    /// One-way content digest used only to compare two copies of the same credential.
    public static func digest(of value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    /// A fresh install with no stored choice defaults OFF: no cloud write before explicit opt-in.
    public static func isSyncEnabled(stored: Bool?) -> Bool { stored ?? false }

    /// Consent adoption: a stored choice (including an explicit per-device `false`) is never
    /// overwritten, and a synchronized consent marker is historical state that never silently
    /// turns sync on after local state is cleared. So the only automatic result is the current state.
    public static func adoptsAccountConsent(stored: Bool?, remoteMarkerMatches _: Bool) -> Bool {
        isSyncEnabled(stored: stored)
    }
}

/// Applies `SyncedCredentialPolicy` to an `AppleCredentialStore`. Turning sync OFF never deletes
/// the synchronized copy (Apple propagates that deletion to every device): it copies the value
/// to the device-only scope and stops reading and writing the synchronized one.
public struct SyncedCredentialReconciler: Sendable {
    public let store: AppleCredentialStore
    // UserDefaults is documented thread-safe (Apple: "can be accessed from any thread") but is not
    // declared Sendable, which Swift 6.4 rejects in a Sendable struct. The property is immutable and
    // only used through those thread-safe accessors.
    nonisolated(unsafe) private let defaults: UserDefaults
    public let enabledDefaultsKey: String
    /// Versioned, content-free marker account/value published on opt-in; nil to skip it.
    public let consent: (account: String, marker: String)?
    /// Synced records, holding no secret, of the accounts deleted while sync was on. They live under
    /// their own service so they are never listed or read as credentials.
    let deletionRecords: AppleCredentialStore

    /// `deletionRecordBackend` nil means the Keychain in `store`'s access group. A store built over
    /// another backend must pass that backend here too.
    public init(
        store: AppleCredentialStore,
        defaults: UserDefaults = .standard,
        enabledDefaultsKey: String,
        consent: (account: String, marker: String)? = nil,
        deletionRecordBackend: AppleCredentialBackend? = nil
    ) {
        self.store = store
        self.defaults = defaults
        self.enabledDefaultsKey = enabledDefaultsKey
        self.consent = consent
        deletionRecords = AppleCredentialStore(
            service: store.service + ".deleted",
            accessGroup: store.accessGroup,
            backend: deletionRecordBackend,
            accountValidator: AppleCredentialStore.arbitraryAccounts
        )
    }

    public var isSyncEnabled: Bool {
        SyncedCredentialPolicy.isSyncEnabled(stored: defaults.object(forKey: enabledDefaultsKey) as? Bool)
    }

    /// `nil` only on authoritative absence; a Keychain failure is surfaced, never read as "absent",
    /// so a failed read can never cause the other copy to overwrite a value that was merely unreadable.
    private func value(_ account: String, _ scope: AppleCredentialScope) -> Result<String?, AppleCredentialError> {
        switch store.read(account, scope: scope) {
        case let .success(text?):
            return .success(text)
        case .success(nil):
            // A non-UTF-8 item also reads back as nil: absence is only authoritative when no item exists.
            switch store.exists(account, scope: scope) {
            case .success(false): return .success(nil)
            case .success(true): return .failure(.unavailable("Keychain item is present but not readable as text."))
            case let .failure(error): return .failure(error)
            }
        case let .failure(error):
            return .failure(error)
        }
    }

    private func lenientValue(_ account: String, _ scope: AppleCredentialScope) -> String? {
        (try? value(account, scope).get()).flatMap { $0 }
    }

    /// Reconciles one account for the ON transition. Any unreadable copy is `.unreadable` and nothing is written.
    public func reconcile(_ account: String) -> CredentialSyncOutcome {
        guard case let .success(remote) = value(account, .synced),
              case let .success(local) = value(account, .device)
        else { return .unreadable }
        switch SyncedCredentialPolicy.decide(remote: remote, local: local) {
        case .nothing: return .unavailable
        case .adoptRemote: return .adoptedRemote
        case .unchanged: return .unchanged
        case .conflict: return .conflict
        case let .seedRemote(local):
            // A leftover copy of what was deleted elsewhere is not sent back; a value saved since is.
            switch deletionRecords.read(account, scope: .synced, broadSynced: true) {
            case .failure: return .unreadable
            case let .success(deleted) where deleted == SyncedCredentialPolicy.digest(of: local): return .conflict
            case .success: break
            }
            guard case .success = store.write(local, account: account, scope: .synced) else { return .unavailable }
            _ = deletionRecords.delete(account, scope: .synced)
            return .seededRemote
        }
    }

    /// Flips the sync switch. ON reconciles every account; OFF copies synced values to the
    /// device-only scope and leaves iCloud untouched. If any synced value cannot be read or copied
    /// down, the switch is NOT turned off (so reads keep seeing the synced copy) and that account is
    /// reported `.unavailable`.
    @discardableResult
    public func setSyncEnabled(_ enabled: Bool, accounts: [String]) -> [String: CredentialSyncOutcome] {
        if enabled {
            defaults.set(true, forKey: enabledDefaultsKey)
            if let consent { _ = store.write(consent.marker, account: consent.account, scope: .synced) }
            var outcomes: [String: CredentialSyncOutcome] = [:]
            for account in accounts { outcomes[account] = reconcile(account) }
            return outcomes
        }
        var failed: [String: CredentialSyncOutcome] = [:]
        for account in accounts {
            switch value(account, .synced) {
            case .success(nil): continue
            case let .success(synced?):
                if case .failure = store.write(synced, account: account, scope: .device) { failed[account] = .unavailable }
            case .failure: failed[account] = .unavailable
            }
        }
        if failed.isEmpty { defaults.set(false, forKey: enabledDefaultsKey) }
        return failed
    }

    /// Reads through the policy: synchronized (falling back to a not-yet-seeded device value)
    /// when sync is on, device-only when off.
    public func read(_ account: String) -> String? {
        (try? readResult(account).get()).flatMap { $0 }
    }

    /// The value only while sync is on and it is not blank.
    public func readWhenSyncEnabled(_ account: String) -> String? {
        guard isSyncEnabled, let value = read(account),
              !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return nil }
        return value
    }

    /// ``read(_:)`` that tells absence from a copy that could not be read. The device copy still
    /// answers for a synchronized one that failed; without it the failure is returned.
    public func readResult(_ account: String) -> Result<String?, AppleCredentialError> {
        guard isSyncEnabled else { return value(account, .device) }
        switch value(account, .synced) {
        case let .success(text?): return .success(text)
        case .success(nil): return value(account, .device)
        case let .failure(error): return lenientValue(account, .device).map { .success($0) } ?? .failure(error)
        }
    }

    /// Writes only the synchronized copy, and nothing at all while sync is off.
    public func writeSynced(_ value: String, account: String) -> Result<Void, AppleCredentialError> {
        guard isSyncEnabled else { return .success(()) }
        return store.write(value, account: account, scope: .synced)
    }

    /// True only when sync is on and the Keychain confirms a synchronized copy.
    public func hasSyncedCopy(_ account: String) -> Bool {
        guard isSyncEnabled else { return false }
        if case .success(true) = store.exists(account, scope: .synced) { return true }
        return false
    }

    /// Writes through the policy. Blank input removes the credential everywhere.
    ///
    /// With sync on, a removal records the deletion first and removes nothing if that fails, and a
    /// saved value drops the record afterwards. A record that could not be dropped is harmless: a
    /// present credential wins over it.
    public func write(_ raw: String, account: String) -> Result<Void, AppleCredentialError> {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            if isSyncEnabled {
                // The record holds the digest of what was deleted; a second removal keeps it.
                let gone = lenientValue(account, .synced) ?? lenientValue(account, .device)
                let recorded = try? deletionRecords.read(account, scope: .synced, broadSynced: true).get()
                let mark = gone.map(SyncedCredentialPolicy.digest(of:)) ?? recorded ?? "deleted"
                if case let .failure(error) = deletionRecords.write(mark, account: account, scope: .synced) {
                    return .failure(error)
                }
            }
            return store.deleteEverywhere(account)
        }
        guard isSyncEnabled else { return store.write(trimmed, account: account, scope: .device) }
        let saved = store.write(trimmed, account: account, scope: .synced)
        if case .success = saved { _ = deletionRecords.delete(account, scope: .synced) }
        return saved
    }
}

/// Where Apple sync stands for one account.
public enum SyncedCopyStatus: Equatable, Sendable {
    case off
    case on(found: Bool)
}

extension SyncedCredentialReconciler {
    /// The Keychain is asked for a synchronized copy only when sync is on.
    public func syncedCopyStatus(_ account: String) -> SyncedCopyStatus {
        isSyncEnabled ? .on(found: hasSyncedCopy(account)) : .off
    }
}
