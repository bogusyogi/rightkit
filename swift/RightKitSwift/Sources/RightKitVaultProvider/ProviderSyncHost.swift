#if canImport(AuthenticationServices) && !os(watchOS)
import Foundation

// The host's one entry point for "the vault changed": it keeps the vault copy and the root key current for the extension,
// then reconciles the system identity store. The host calls these from wherever it learns of the event.
//
// The order is part of the rule. A change installs the copy, then holds the key for this session, then syncs the
// identities, so an identity never names a record the extension cannot yet fill. Removal clears the identities even when a
// file step fails, and the failure is then thrown. A refresh that started before a lock, a sign-out or an invalidated key
// sets no session key and writes no identities after it. A copy already being written at that moment is completed; a
// sign-out then removes it. Await the lock, sign-out or invalidation before the next refresh, and refresh again after a
// `failed` or an overtaken answer.

@available(iOS 17.0, macOS 14.0, *)
public final class ProviderSyncHost: @unchecked Sendable {
    private let enrollment: VaultCopyEnrollment
    private let coordinator: IdentitySyncCoordinator
    private let keyBox: KeyBox

    /// `identitySource` builds the identity reader for the vault copy at the given URL, from a key the host holds for this
    /// session. The host supplies it, since reading the copy is the host's own binding to its vault library.
    public convenience init(configuration: ProviderConfiguration, rootKeys: RootKeyStore,
                            store: IdentityStoreClient = ASIdentityStoreClient(),
                            minimumProtection: RootKeyProtection = .biometryCurrentSet,
                            identitySource: @escaping @Sendable (_ vaultURL: URL, _ rootKey: @escaping @Sendable () async throws -> Data) -> IdentitySource) throws {
        guard let vaultURL = configuration.vaultFileURL() else { throw EnrollmentError.containerUnavailable }
        self.init(vaultURL: vaultURL, rootKeys: rootKeys, store: store, clearPolicy: configuration.identityClearPolicy,
                  minimumProtection: minimumProtection, identitySource: identitySource)
    }

    /// For tests: the vault file's place without an App Group container.
    init(vaultURL: URL, rootKeys: RootKeyStore, store: IdentityStoreClient,
         clearPolicy: IdentityClearPolicy = .onSignOutOnly, minimumProtection: RootKeyProtection = .biometryCurrentSet,
         identitySource: @Sendable (_ vaultURL: URL, _ rootKey: @escaping @Sendable () async throws -> Data) -> IdentitySource) {
        let box = KeyBox()
        self.enrollment = VaultCopyEnrollment(vaultURL: vaultURL, rootKeys: rootKeys, minimumProtection: minimumProtection)
        self.keyBox = box
        self.coordinator = IdentitySyncCoordinator(
            source: identitySource(vaultURL, { try box.get() }),
            store: store,
            clearPolicy: clearPolicy
        )
    }

    /// The vault was unlocked: refresh the copy, remember the key for this session's sync, replace the identities.
    @discardableResult
    public func vaultUnlocked(sealedVault: Data, rootKey: Data) async throws -> IdentitySyncOutcome {
        try await refresh(sealedVault: sealedVault, rootKey: rootKey)
    }

    /// An item was saved (login or passkey).
    @discardableResult
    public func itemSaved(sealedVault: Data, rootKey: Data) async throws -> IdentitySyncOutcome {
        try await refresh(sealedVault: sealedVault, rootKey: rootKey)
    }

    /// An item was deleted. The copy is replaced first, so the vault no longer holds the record the identity names.
    @discardableResult
    public func itemDeleted(sealedVault: Data, rootKey: Data) async throws -> IdentitySyncOutcome {
        try await refresh(sealedVault: sealedVault, rootKey: rootKey)
    }

    /// A sync pass brought in changes.
    @discardableResult
    public func vaultSynced(sealedVault: Data, rootKey: Data) async throws -> IdentitySyncOutcome {
        try await refresh(sealedVault: sealedVault, rootKey: rootKey)
    }

    /// The vault file on this device changed or was opened where it lies: replace the identities without writing it. The
    /// file has other writers (the extension, sync), and writing back bytes read earlier would undo theirs.
    @discardableResult
    public func vaultChanged(rootKey: Data) async -> IdentitySyncOutcome {
        let generation = coordinator.generation
        let ticket = generation.current
        generation.ifCurrent(ticket) { keyBox.set(rootKey) }
        return await coordinator.handle(.synced)
    }

    /// The vault locked. The session's key is forgotten; the identities are cleared only under `onEveryLock`. The vault copy
    /// and the Keychain item stay: they are what lets the next fill work cold.
    @discardableResult
    public func vaultLocked() async -> IdentitySyncOutcome {
        endSession()
        let keyBox = self.keyBox
        return await coordinator.handle(.locked) { keyBox.clear() }
    }

    /// The account left this device: the copy, the key and every identity go. The identities are cleared even when a file
    /// step fails; that failure is then thrown.
    @discardableResult
    public func signedOut() async throws -> IdentitySyncOutcome {
        endSession()
        let enrollment = self.enrollment
        let keyBox = self.keyBox
        let removal = Removal()
        let outcome = await coordinator.clear {
            keyBox.clear()
            removal.run { try enrollment.remove() }
        }
        if let failure = removal.failure { throw failure }
        return outcome
    }

    /// The biometric set changed or the key item is gone: the extension can no longer open the copy. Clear the identities
    /// so AutoFill stops suggesting entries it cannot fill; the next unlock enrols again.
    @discardableResult
    public func rootKeyInvalidated() async -> IdentitySyncOutcome {
        endSession()
        let keyBox = self.keyBox
        return await coordinator.handle(.rootKeyInvalidated) { keyBox.clear() }
    }

    /// Ends what earlier refreshes may write, then forgets the key.
    private func endSession() {
        coordinator.generation.advance()
        keyBox.clear()
    }

    private func refresh(sealedVault: Data, rootKey: Data) async throws -> IdentitySyncOutcome {
        let generation = coordinator.generation
        let ticket = generation.current
        let enrollment = self.enrollment
        let keyBox = self.keyBox
        return try await coordinator.refresh(since: ticket) {
            // Copy and key first, so the identities never name a record the extension cannot yet fill.
            try enrollment.install(sealedVault: sealedVault, rootKey: rootKey)
            generation.ifCurrent(ticket) { keyBox.set(rootKey) }
        }
    }
}

/// Keeps the error of the removal step until the identities are cleared.
private final class Removal: @unchecked Sendable {
    private let lock = NSLock()
    private var error: Error?

    var failure: Error? {
        lock.lock(); defer { lock.unlock() }
        return error
    }

    func run(_ body: () throws -> Void) {
        do {
            try body()
        } catch {
            lock.lock(); defer { lock.unlock() }
            self.error = error
        }
    }
}

/// The key the host holds for this session, for the identity source only. Cleared on lock.
private final class KeyBox: @unchecked Sendable {
    private let lock = NSLock()
    private var key: Data?

    func set(_ value: Data) {
        lock.lock(); defer { lock.unlock() }
        wipe()
        key = value.withUnsafeBytes { Data($0) }
    }

    func clear() {
        lock.lock(); defer { lock.unlock() }
        wipe()
    }

    private func wipe() {
        if let count = key?.count { key?.resetBytes(in: 0..<count) }
        key = nil
    }

    /// A copy of its own, so the reader can zero it.
    func get() throws -> Data {
        lock.lock(); defer { lock.unlock() }
        guard let key else { throw ProviderError.needsApp(.notEnrolled) }
        return key.withUnsafeBytes { Data($0) }
    }
}
#endif
