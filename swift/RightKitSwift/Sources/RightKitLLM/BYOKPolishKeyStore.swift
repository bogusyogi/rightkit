import Foundation

/// Reuses host credential handles without creating Keychain items or changing sync policy.
/// Provider IDs, preference keys & migration identity must match existing persisted values.
@MainActor
public struct BYOKPolishKeyStore {
    public struct CredentialHandles {
        /// Nil only when no key is stored; throws when one may be there but cannot be read.
        public let read: (String) throws -> String?
        public let write: (String, String) throws -> Void
        /// Throws when the key may still be stored or be brought back.
        public let removeEverywhere: (String) throws -> Void
        public let hasCompletedMigration: () -> Bool
        /// False when the old key could not be read or moved, so it is tried again at the next launch.
        public let migrateLegacyItem: (_ service: String, _ provider: String) -> Bool
        public let markMigrationComplete: () -> Void

        public init(
            read: @escaping (String) throws -> String?,
            write: @escaping (_ key: String, _ provider: String) throws -> Void,
            removeEverywhere: @escaping (String) throws -> Void,
            hasCompletedMigration: @escaping () -> Bool,
            migrateLegacyItem: @escaping (_ service: String, _ provider: String) -> Bool,
            markMigrationComplete: @escaping () -> Void
        ) {
            self.read = read
            self.write = write
            self.removeEverywhere = removeEverywhere
            self.hasCompletedMigration = hasCompletedMigration
            self.migrateLegacyItem = migrateLegacyItem
            self.markMigrationComplete = markMigrationComplete
        }
    }

    public enum KeyState: Equatable, Sendable { case saved, missing, unreadable }

    public let providerIDs: [String]
    private let defaults: UserDefaults
    private let selectedProviderKey: String
    private let lastOutcomeKey: String
    private let defaultProvider: String
    private let legacyService: String
    private let consentKeyPrefix: String?
    private let credentials: CredentialHandles

    /// `consentKeyPrefix` plus a provider ID is the preference that records permission to send text to that provider.
    /// Without a prefix no permission can be recorded and `hasCloudConsent` is always false.
    public init(
        providerIDs: [String], defaults: UserDefaults = .standard,
        selectedProviderKey: String, lastOutcomeKey: String, defaultProvider: String,
        legacyService: String, consentKeyPrefix: String? = nil, credentials: CredentialHandles
    ) {
        self.providerIDs = providerIDs
        self.defaults = defaults
        self.selectedProviderKey = selectedProviderKey
        self.lastOutcomeKey = lastOutcomeKey
        self.defaultProvider = defaultProvider
        self.legacyService = legacyService
        self.consentKeyPrefix = consentKeyPrefix
        self.credentials = credentials
    }

    public func lastPolishOutcome() -> String { defaults.string(forKey: lastOutcomeKey) ?? "" }
    public func saveLastPolishOutcome(_ outcome: String) { defaults.set(outcome, forKey: lastOutcomeKey) }

    /// `validProviderIDs` includes local/on-device choices, which need no saved key.
    public func selectedProvider(validProviderIDs: [String]) -> String {
        guard let raw = defaults.string(forKey: selectedProviderKey), validProviderIDs.contains(raw) else {
            return defaultProvider
        }
        return raw
    }
    public func saveSelectedProvider(_ provider: String) { defaults.set(provider, forKey: selectedProviderKey) }
    public func hasKey(for provider: String) -> Bool { key(for: provider)?.isEmpty == false }
    public func key(for provider: String) -> String? { (try? credentials.read(provider)).flatMap { $0 } }
    public func keyState(for provider: String) -> KeyState {
        do { return try credentials.read(provider)?.isEmpty == false ? .saved : .missing } catch { return .unreadable }
    }
    public func save(_ key: String, for provider: String) throws {
        guard !key.isEmpty else { try deleteKey(for: provider); return }
        try credentials.write(key, provider)
    }
    /// Only explicit user deletion calls this; disabling sync must never use it.
    /// It also withdraws the provider's cloud permission, so a key added later asks again.
    public func deleteKey(for provider: String) throws {
        revokeCloudConsent(for: provider)
        if !credentials.hasCompletedMigration() { defaults.set(true, forKey: migratedKey(provider)) }
        try credentials.removeEverywhere(provider)
    }

    public func hasCloudConsent(for provider: String) -> Bool {
        consentKeyPrefix.map { defaults.bool(forKey: $0 + provider) } ?? false
    }
    public func grantCloudConsent(for provider: String) {
        if let consentKeyPrefix { defaults.set(true, forKey: consentKeyPrefix + provider) }
    }
    public func revokeCloudConsent(for provider: String) {
        if let consentKeyPrefix { defaults.removeObject(forKey: consentKeyPrefix + provider) }
    }

    public func savedProviders() -> Set<String> { Set(providerIDs.filter { hasKey(for: $0) }) }

    /// Returns credentials through RightKitLLM's existing Sendable one-shot source.
    /// Map persisted IDs to transport IDs explicitly (for example mixed-case legacy IDs).
    public func credentialSource(providerID: (String) -> String) -> StaticLLMCredentials {
        var values: [String: String] = [:]
        for provider in providerIDs {
            if let key = key(for: provider), !key.isEmpty { values[providerID(provider)] = key }
        }
        return StaticLLMCredentials(values)
    }

    /// Moves each provider's old key once. Until every one is settled the whole is not marked done.
    public func migrateLegacyKeysIfNeeded() {
        guard !credentials.hasCompletedMigration() else { return }
        for provider in providerIDs where !defaults.bool(forKey: migratedKey(provider)) {
            if credentials.migrateLegacyItem(legacyService, provider) {
                defaults.set(true, forKey: migratedKey(provider))
            }
        }
        guard providerIDs.allSatisfy({ defaults.bool(forKey: migratedKey($0)) }) else { return }
        credentials.markMigrationComplete()
        for provider in providerIDs { defaults.removeObject(forKey: migratedKey(provider)) }
    }

    /// One provider's move is settled: done, or its key was deleted by the user since, so the old
    /// value must not come back.
    private func migratedKey(_ provider: String) -> String { "\(legacyService).migrated.\(provider)" }
}
