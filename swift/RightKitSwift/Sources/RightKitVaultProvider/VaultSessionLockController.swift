#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

/// Session lifecycle phase for a native Apple vault host app.
public enum VaultSessionPhase: Equatable, Sendable {
    /// No local vault copy is on this device yet (show Pairing / Recovery / Enrol).
    case unpaired
    /// The vault copy is on this device, currently locked; no root key is held in memory.
    case locked
    /// Biometric or passphrase unlock is actively in flight.
    case unlocking
    /// Vault is unlocked for the active foreground session.
    case unlocked(unlockedAt: Date)
    /// The enrolled biometric set changed (`.biometryCurrentSet` invalidated the Keychain item);
    /// re-enrolment with the master password or Recovery Kit is required.
    case biometricsInvalidated
    /// The device was revoked from the account roster; local state has been cleared.
    case revoked
}

/// Why the last attempt to unlock did not open the vault. It carries nothing that would help guess a password.
public enum VaultUnlockFailure: Equatable, Sendable {
    /// The vault was read and this password does not open it.
    case wrongPassword
    /// There is no vault copy on this device.
    case vaultMissing
    /// The vault, or the key kept for it, could not be read just now. The password was not judged; try again.
    case storeUnreadable
    /// The vault file is damaged or was written by a newer version. No password helps.
    case vaultDamaged
    /// Face ID, Touch ID or the passcode check did not succeed.
    case verificationFailed

    /// What the vault core's answer to a password means.
    init(enrolling error: Error) {
        switch error as? ProviderError {
        case .needsApp(.vaultKeyMismatch)?: self = .wrongPassword
        case .needsApp(.vaultUnreadable)?: self = .vaultDamaged
        case .needsApp(.notEnrolled)?: self = .vaultMissing
        default: self = .storeUnreadable
        }
    }

    var words: String {
        switch self {
        case .wrongPassword: return "That password did not unlock the vault."
        case .vaultMissing: return "No vault found on this device."
        case .storeUnreadable: return "The vault on this device could not be read. Try again."
        case .vaultDamaged: return "The vault on this device is damaged or was written by a newer version."
        case .verificationFailed: return "Biometric verification did not succeed."
        }
    }
}

/// Manages biometric/passphrase unlock, background and inactivity auto-lock, root-key zeroization,
/// and `ProviderSyncHost` synchronization for Apple vault apps. All policy and state transitions
/// live here in RightKit (Rule 2.1).
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultSessionLockController {
    public private(set) var phase: VaultSessionPhase
    public private(set) var isAutoFillEnabled: Bool?
    public private(set) var isAskingBiometry = false
    public private(set) var lastError: String?
    /// The reason the last unlock attempt failed; nil while none has, and after one was cancelled. `lastError` has words
    /// for it.
    public private(set) var unlockFailure: VaultUnlockFailure?
    public private(set) var lastIdentitySyncOutcome: IdentitySyncOutcome?
    public var backgroundGraceSeconds: TimeInterval
    public var inactivityTimeoutSeconds: TimeInterval

    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let rootKeys: RootKeyStore
    @ObservationIgnored private let syncHost: ProviderSyncHost?
    @ObservationIgnored private let identityStore: IdentityStoreClient
    @ObservationIgnored private let enrolLibrary: any VaultCopyEnrolLibrary
    @ObservationIgnored private let now: @Sendable () -> Date
    /// The host's lock rule (now, last activity, backgrounded since). nil keeps the two intervals above.
    @ObservationIgnored private let mustLock: (@Sendable (Date, Date, Date?) -> Bool)?
    @ObservationIgnored private var activeRootKey: Data?
    @ObservationIgnored private var lockGeneration: UInt64 = 0
    @ObservationIgnored private var inFlightSyncTask: Task<Void, Never>?
    @ObservationIgnored private var backgroundedAt: Date?
    @ObservationIgnored private var lastActivityAt: Date?
    @ObservationIgnored private var onLockHandlers: [@MainActor () -> Void] = []
    @ObservationIgnored private let verifier: (any UserVerifier)?
    /// Counted at every change of the stored key, so that a view reading `deviceUnlockIsOn` is drawn again.
    private var storedKeyChanges = 0
    /// Counts the turnings-off: what was asked for before one stores no key after it.
    @ObservationIgnored private var offCount: UInt64 = 0
    /// Set the moment the person turns device unlock off, cleared only when they turn it on: until then nothing stores a
    /// key, whatever was in flight and whatever phase it leaves behind.
    @ObservationIgnored private var turnedOff = false
    /// How often a write was reported, for tests.
    @ObservationIgnored private(set) var vaultMutations = 0
    /// Told of every write of this app, for the sync that sends it.
    @ObservationIgnored var onVaultWritten: (@MainActor () -> Void)?

    /// Sign-outs that have not yet removed the vault copy and its key.
    @ObservationIgnored private var signOutsPending = 0
    /// True while a new vault copy and key are being installed. An unlock then could read the old key and write it back.
    @ObservationIgnored private var isAdopting = false
    /// A root key another device rotated, held only while it is being stored or while a key is still on its way into the
    /// session: that one may be the old key.
    @ObservationIgnored private var rotatedKey: WipedKey?
    @ObservationIgnored private var rotationsStoring = 0

    public init(
        vaultURL: URL?,
        rootKeys: RootKeyStore,
        syncHost: ProviderSyncHost?,
        identityStore: IdentityStoreClient = ASIdentityStoreClient(),
        enrolLibrary: any VaultCopyEnrolLibrary,
        backgroundGraceSeconds: TimeInterval = 15,
        inactivityTimeoutSeconds: TimeInterval = 300,
        now: @escaping @Sendable () -> Date = { Date() },
        mustLock: (@Sendable (Date, Date, Date?) -> Bool)? = nil,
        verifier: (any UserVerifier)? = nil
    ) {
        var hasCopy = false
        if let vaultURL { hasCopy = FileManager.default.fileExists(atPath: vaultURL.path) }
        self.phase = hasCopy ? .locked : .unpaired
        if let vaultURL {
            if !hasCopy {
                // A Keychain item outlives the app: with no vault file it is nobody's.
                try? rootKeys.discardKeys(for: vaultURL)
            } else if !rootKeys.exists(), let chooser = rootKeys as? ChooserKeySessionStore, chooser.indexKeyExists() {
                try? chooser.removeIndexKey()
            }
        }
        #if canImport(LocalAuthentication)
        self.verifier = verifier ?? LocalAuthenticationVerifier()
        #else
        self.verifier = verifier
        #endif
        self.mustLock = mustLock
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.syncHost = syncHost
        self.identityStore = identityStore
        self.enrolLibrary = enrolLibrary
        self.backgroundGraceSeconds = backgroundGraceSeconds
        self.inactivityTimeoutSeconds = inactivityTimeoutSeconds
        self.now = now
    }

    public var isUnlocked: Bool {
        if case .unlocked = phase { return true }
        return false
    }

    public var rootKeyProtection: RootKeyProtection {
        rootKeys.protection
    }

    /// True while the root key is stored behind Face ID, Touch ID or the passcode. It is all there is to the choice.
    public var deviceUnlockIsOn: Bool {
        _ = storedKeyChanges
        return rootKeys.isStored(for: vaultURL)
    }

    /// The one-time clearing of a key that an earlier version stored without asking, so that the app can ask. It does
    /// nothing once it has succeeded. Call it at start, before the switch is drawn.
    public func turnOffDeviceUnlockOnce(defaults: UserDefaults = .standard) async throws {
        let done = "rightkit.vault.deviceUnlock.cleared"
        guard !defaults.bool(forKey: done) else { return }
        try await turnOffDeviceUnlock()
        defaults.set(true, forKey: done)
    }

    /// Before a vault is set up on a device that had none: a stored key is nobody's.
    func discardStoredKeys() {
        try? rootKeys.discardKeys(for: vaultURL)
        storedKeyChanges += 1
    }

    /// Verifies the person, then stores the open session's key. Throws, with nothing stored, when the vault is locked or
    /// locks meanwhile, when the person cancels and when the key cannot be stored.
    public func turnOnDeviceUnlock(reason: String) async throws {
        guard isUnlocked else { throw ProviderError.failed("unlock the vault first") }
        let generation = lockGeneration
        let offs = offCount
        try await verifyPerson(reason: reason)
        try await inOrder {
            guard self.lockGeneration == generation, self.isUnlocked, self.offCount == offs,
                  var key = self.activeRootKey?.withUnsafeBytes({ Data($0) })
            else { throw ProviderError.failed("the vault locked first") }
            defer {
                key.resetBytes(in: 0..<key.count)
                self.storedKeyChanges += 1
            }
            do {
                try self.rootKeys.store(key)
            } catch {
                try? self.rootKeys.removeKeys()
                throw error
            }
            self.turnedOff = false
            UnownedKeys.mark(false, self.vaultURL)
        }
    }

    /// Removes the stored root key and chooser index key. An open session goes on, and AutoFill keeps its identities: it
    /// asks for the master password. Throws when a key could not be removed.
    public func turnOffDeviceUnlock() async throws {
        offCount &+= 1
        turnedOff = true
        // The person turned it off: no password and no vault that comes in may store a key again. Before the wait for its
        // turn, since both read the phase at their start; and after it, for a face change seen meanwhile.
        if phase == .biometricsInvalidated { phase = .locked }
        try await inOrder {
            defer { self.storedKeyChanges += 1 }
            if self.phase == .biometricsInvalidated { self.phase = .locked }
            try self.rootKeys.discardKeys(for: self.vaultURL)
        }
    }

    func verifyPerson(reason: String) async throws {
        guard let verifier, !isAskingBiometry else { throw ProviderError.verificationFailed }
        isAskingBiometry = true
        defer { isAskingBiometry = false }
        try await verifier.verify(reason: reason)
    }

    public var biometryKind: BiometryKind {
        #if canImport(LocalAuthentication)
        return SystemOwnerAuthentication.biometryKind
        #else
        return .none
        #endif
    }

    /// True when the app switcher privacy veil should obscure vault content.
    public func coversPrivacyScreen(sceneActive: Bool) -> Bool {
        guard !isAskingBiometry else { return false }
        return !sceneActive && isUnlocked
    }

    /// Registers a callback invoked immediately when the vault locks (e.g. to clear revealed secrets).
    public func registerOnLock(_ handler: @escaping @MainActor () -> Void) {
        onLockHandlers.append(handler)
    }

    /// Refreshes whether the system AutoFill credential provider toggle is switched on.
    public func refreshAutoFillState() async {
        isAutoFillEnabled = await identityStore.isEnabled()
    }

    /// Re-checks local enrolment state on disk and in Keychain without prompting.
    public func refreshEnrollmentState() {
        guard !isUnlocked else { return }
        let hasCopy = vaultURL.map { FileManager.default.fileExists(atPath: $0.path) } ?? false
        if hasCopy {
            if phase == .unpaired { phase = .locked }
        } else if phase == .locked {
            phase = .unpaired
        }
    }

    /// Updates user activity timestamp while unlocked.
    public func recordUserActivity() {
        guard isUnlocked else { return }
        lastActivityAt = now()
    }

    /// Call on scene backgrounding. Ignored while the biometric system prompt is active.
    public func didEnterBackground() {
        guard !isAskingBiometry else { return }
        if backgroundedAt == nil {
            backgroundedAt = now()
        }
        if backgroundGraceSeconds <= 0 && (isUnlocked || phase == .unlocking) {
            beginLockTransition()
            let syncTask = enqueueSyncHostLock()
            Task { await syncTask.value }
        }
    }

    /// Call when the scene becomes active. Locks if background grace or inactivity timeout elapsed.
    @discardableResult
    public func didBecomeActive() async -> Bool {
        let current = now()
        defer { backgroundedAt = nil }
        await refreshAutoFillState()
        guard isUnlocked else { return false }
        if let mustLock {
            guard mustLock(current, lastActivityAt ?? current, backgroundedAt) else { return false }
            await lock()
            return true
        }
        if let since = backgroundedAt, current.timeIntervalSince(since) >= backgroundGraceSeconds {
            await lock()
            return true
        }
        if let active = lastActivityAt, current.timeIntervalSince(active) >= inactivityTimeoutSeconds {
            await lock()
            return true
        }
        return false
    }

    /// Periodic timer check for foreground inactivity timeout.
    @discardableResult
    public func checkInactivityTimeout() async -> Bool {
        guard isUnlocked, let active = lastActivityAt else { return false }
        if let mustLock {
            guard mustLock(now(), active, nil) else { return false }
            await lock()
            return true
        }
        guard now().timeIntervalSince(active) >= inactivityTimeoutSeconds else { return false }
        await lock()
        return true
    }

    /// Only while `deviceUnlockIsOn`; otherwise the master password opens the vault (`enrolWithPassphrase`).
    /// Unlocks the vault by reading the 32-byte Account Root Key from Keychain under fresh biometry.
    /// Captures a monotonic lock generation before awaiting Keychain release; if a lock, background-lock,
    /// timeout-lock, or sign-out occurs in flight, the released key is zeroed in place and the session stays locked.
    @discardableResult
    public func unlockWithBiometry(reason: String = "Unlock your vault") async -> Bool {
        guard !isAskingBiometry else { return false }
        unlockFailure = nil
        guard signOutsPending == 0 else {
            lastError = "Sign-out is still finishing."
            return false
        }
        guard !isAdopting else {
            lastError = "The vault is still being set up."
            return false
        }
        lockIfOpen()
        guard let vaultURL, FileManager.default.fileExists(atPath: vaultURL.path) else {
            phase = .unpaired
            fail(.vaultMissing)
            return false
        }
        guard rootKeys.isStored(for: vaultURL) else {
            if phase != .biometricsInvalidated { phase = .locked }
            lastError = "Unlock with your master password."
            return false
        }
        let generation = lockGeneration
        let offs = offCount
        isAskingBiometry = true
        phase = .unlocking
        lastError = nil
        defer {
            isAskingBiometry = false
            forgetRotatedKey()
        }
        do {
            var releasedKey: Data? = try await rootKeys.read(reason: reason)
            guard lockGeneration == generation else {
                zeroizeOptional(&releasedKey)
                return false
            }
            guard releasedKey?.count == 32 else {
                zeroizeOptional(&releasedKey)
                phase = .locked
                fail(.storeUnreadable)
                return false
            }
            // A rotation that came in while the prompt was open beats what the prompt released.
            if let newest = rotatedKey {
                zeroizeOptional(&releasedKey)
                releasedKey = newest.bytes.withUnsafeBytes { Data($0) }
            }
            // Transfer sole ownership of releasedKey into activeRootKey without CoW aliasing.
            wipeActiveRootKey()
            activeRootKey = releasedKey
            releasedKey = nil
            let timestamp = now()
            lastActivityAt = timestamp
            phase = .unlocked(unlockedAt: timestamp)
            if let syncHost, let syncKey = WipedKey(activeRootKey) {
                _ = try? await runSerializedRefresh(expectedGeneration: generation) {
                    await syncHost.vaultChanged(rootKey: syncKey.bytes)
                }
            }
            return lockGeneration == generation
        } catch let error as ProviderError {
            guard lockGeneration == generation else { return false }
            switch error {
            case .userCancelled:
                phase = .locked
                lastError = nil
            case .needsApp(.biometricsChanged):
                lockGeneration &+= 1
                wipeActiveRootKey()
                // Turned off while the prompt was open: then nothing may store the key again.
                phase = offCount == offs ? .biometricsInvalidated : .locked
                lastError = offCount == offs
                    ? "Biometrics changed. Re-enrol with your master password to re-enable biometric unlock."
                    : "Unlock with your master password."
                await enqueueSyncHostInvalidated().value
            case .needsApp(.notEnrolled):
                lockGeneration &+= 1
                wipeActiveRootKey()
                storedKeyChanges += 1
                phase = .locked
                lastError = "Unlock with your master password."
            case .verificationFailed:
                phase = .locked
                fail(.verificationFailed)
            default:
                phase = .locked
                fail(.storeUnreadable)
            }
            return false
        } catch {
            guard lockGeneration == generation else { return false }
            phase = .locked
            fail(.storeUnreadable)
            return false
        }
    }

    /// Installs a sealed vault copy + 32-byte root key (from re-enrolment or host setup),
    /// refreshes `ProviderSyncHost`, and enters the unlocked session unless overtaken by a lock/sign-out.
    /// Copies the caller-supplied `rootKey` bytes into an owned buffer; the caller remains responsible
    /// for clearing its own buffer.
    public func adoptEnrolledVault(sealedVault: Data, rootKey: Data) async throws {
        guard rootKey.count == 32 else { throw ProviderError.failed("root key must be 32 bytes") }
        guard signOutsPending == 0 else { throw ProviderError.failed("sign-out is still finishing") }
        guard !isAskingBiometry, !isAdopting else { throw ProviderError.failed("another unlock is still finishing") }
        isAdopting = true
        defer {
            isAdopting = false
            forgetRotatedKey()
        }
        let generation = lockGeneration
        var ownedKey: Data? = rootKey.withUnsafeBytes { Data($0) }
        defer { zeroizeOptional(&ownedKey) }
        lastError = nil
        unlockFailure = nil
        // Renewing is only for a vault of the same account that was here.
        let sameVault = vaultURL.map { VaultAccount.isKept(at: $0, by: sealedVault) } ?? false
        if !sameVault { discardStoredKeys() }
        let restore = sameVault && phase == .biometricsInvalidated
        let offs = offCount
        if let syncHost, let syncKey = WipedKey(rootKey) {
            _ = try await runSerializedRefresh(expectedGeneration: generation) {
                try await syncHost.vaultUnlocked(sealedVault: sealedVault, rootKey: syncKey.bytes)
            }
            guard lockGeneration == generation else { return }
            if restore, offCount == offs { try renewStoredKey(rootKey, restore: true) }
        } else if let vaultURL {
            try sealedVault.write(to: vaultURL, options: .atomic)
            try renewStoredKey(rootKey, restore: restore && offCount == offs)
            guard lockGeneration == generation else { return }
        }
        wipeActiveRootKey()
        activeRootKey = ownedKey
        ownedKey = nil
        let timestamp = now()
        lastActivityAt = timestamp
        phase = .unlocked(unlockedAt: timestamp)
    }

    /// Takes the root key of a vault file already on this device (installed at pairing or recovery, or just opened with
    /// the password): replaces the identities and enters the unlocked session. The key stays in memory only, unless one
    /// is already stored, which it then replaces. The file is not rewritten. A lock or sign-out that comes in between wins:
    /// the session stays locked, without an error.
    public func adoptInstalledVault(rootKey: Data) async throws {
        try await adoptInstalledVault(rootKey: rootKey, restore: false)
    }

    /// Takes the root key another device rotated, which a sync pass brought. A session locked meanwhile stays locked:
    /// only the key stored for Face ID or Touch ID is replaced, or it would open nothing. An open one takes the key, and
    /// so does one whose key is still on its way in, whichever of the two arrives first.
    func adoptRotatedRootKey(_ rootKey: Data) async throws {
        guard rootKey.count == 32 else { throw ProviderError.failed("root key must be 32 bytes") }
        guard signOutsPending == 0, let key = WipedKey(rootKey) else { return }
        rotatedKey = key
        rotationsStoring += 1
        defer {
            rotationsStoring -= 1
            // An unlock or a set-up still in flight takes it and forgets it.
            if phase != .unlocking && !isAdopting { forgetRotatedKey() }
        }
        let generation = lockGeneration
        if isUnlocked {
            wipeActiveRootKey()
            activeRootKey = key.bytes.withUnsafeBytes { Data($0) }
        }
        try await inOrder { try self.renewStoredKey(key.bytes, restore: false) }
        guard isUnlocked, lockGeneration == generation, let syncHost else { return }
        _ = try await runSerializedRefresh(expectedGeneration: generation) {
            await syncHost.vaultChanged(rootKey: key.bytes)
        }
    }

    private func forgetRotatedKey() {
        if rotationsStoring == 0 { rotatedKey = nil }
    }

    /// `restore` stores the key again where a change of the enrolled faces or fingers took the stored one away.
    private func adoptInstalledVault(rootKey: Data, restore: Bool) async throws {
        guard rootKey.count == 32 else { throw ProviderError.failed("root key must be 32 bytes") }
        guard signOutsPending == 0 else { throw ProviderError.failed("sign-out is still finishing") }
        guard !isAskingBiometry, !isAdopting else { throw ProviderError.failed("another unlock is still finishing") }
        isAdopting = true
        defer {
            isAdopting = false
            forgetRotatedKey()
        }
        let generation = lockGeneration
        var ownedKey: Data? = (rotatedKey?.bytes ?? rootKey).withUnsafeBytes { Data($0) }
        defer { zeroizeOptional(&ownedKey) }
        lastError = nil
        unlockFailure = nil
        try renewStoredKey(rotatedKey?.bytes ?? rootKey, restore: restore)
        if let syncHost, let syncKey = WipedKey(rotatedKey?.bytes ?? rootKey) {
            _ = try await runSerializedRefresh(expectedGeneration: generation) {
                await syncHost.vaultChanged(rootKey: syncKey.bytes)
            }
        }
        guard lockGeneration == generation else { return }
        if let newest = rotatedKey {
            zeroizeOptional(&ownedKey)
            ownedKey = newest.bytes.withUnsafeBytes { Data($0) }
        }
        wipeActiveRootKey()
        activeRootKey = ownedKey
        ownedKey = nil
        let timestamp = now()
        lastActivityAt = timestamp
        phase = .unlocked(unlockedAt: timestamp)
    }

    /// Opens the local vault copy with the master password, also after a biometric set change,
    /// via `rkvp_vault_enrol`. It stores no key unless one was stored before.
    @discardableResult
    public func enrolWithPassphrase(password: String) async -> Bool {
        guard !isAskingBiometry else { return false }
        unlockFailure = nil
        guard signOutsPending == 0 else {
            lastError = "Sign-out is still finishing."
            return false
        }
        guard !isAdopting else {
            lastError = "The vault is still being set up."
            return false
        }
        lockIfOpen()
        let wasInvalidated = phase == .biometricsInvalidated
        guard let vaultURL, FileManager.default.fileExists(atPath: vaultURL.path) else {
            fail(.vaultMissing)
            return false
        }
        let generation = lockGeneration
        phase = .unlocking
        lastError = nil
        let resting: VaultSessionPhase = wasInvalidated ? .biometricsInvalidated : .locked
        // A C string cannot carry either: such a password opens nothing.
        guard !password.isEmpty, !password.utf8.contains(0) else {
            phase = resting
            fail(.wrongPassword)
            return false
        }
        var unwrappedKey: Data?
        defer { zeroizeOptional(&unwrappedKey) }
        do {
            unwrappedKey = try enrolLibrary.enrol(path: vaultURL.path, password: password)
        } catch {
            guard lockGeneration == generation else { return false }
            phase = resting
            fail(VaultUnlockFailure(enrolling: error))
            return false
        }
        // From here on the password was right: what fails is the reading or keeping of the key.
        do {
            guard lockGeneration == generation else { return false }
            guard unwrappedKey?.count == 32 else { throw ProviderError.failed("the unwrapped key has the wrong length") }
            guard var handoffKey = unwrappedKey?.withUnsafeBytes({ Data($0) }) else { return false }
            zeroizeOptional(&unwrappedKey)
            defer { handoffKey.resetBytes(in: 0..<handoffKey.count) }
            try await adoptInstalledVault(rootKey: handoffKey, restore: wasInvalidated)
            return lockGeneration == generation && isUnlocked
        } catch {
            guard lockGeneration == generation else { return false }
            phase = resting
            fail(.storeUnreadable)
            return false
        }
    }

    /// Hands an independent temporary copy of the unlocked session root key to `body`.
    /// `body` must not retain the passed `Data` after returning so the temporary copy is zeroed in place.
    public func withActiveRootKey<T>(countsAsActivity: Bool = true,
                                     _ body: (Data) async throws -> T) async throws -> T {
        guard isUnlocked, var copy = activeRootKey?.withUnsafeBytes({ Data($0) }) else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        // A background pass is not the person: it must not put off the idle lock.
        if countsAsActivity { recordUserActivity() }
        defer { copy.resetBytes(in: 0..<copy.count) }
        return try await body(copy)
    }

    /// Notifies `ProviderSyncHost` after a host-app write (new login or passkey) so `ASCredentialIdentityStore`
    /// atomically reflects the latest vault copy, serialized with lock and sign-out operations.
    /// `written: false` is a change that came with a sync, which has nothing to send.
    public func notifyVaultMutated(written: Bool = true) async {
        vaultMutations += 1
        if written { onVaultWritten?() }
        // A vault being installed refreshes the identities itself, with the new key.
        guard !isAdopting, let syncHost, let syncKey = WipedKey(activeRootKey) else { return }
        let generation = lockGeneration
        _ = try? await runSerializedRefresh(expectedGeneration: generation) {
            await syncHost.vaultChanged(rootKey: syncKey.bytes)
        }
    }

    /// Immediately locks the session, advances the lock generation counter, zeroes in-memory key bytes
    /// in place, notifies listeners, and updates `ProviderSyncHost`.
    public func lock() async {
        beginLockTransition()
        await enqueueSyncHostLock().value
    }

    /// Signs out of the account on this device: advances the lock generation counter, zeroes in-memory
    /// key bytes in place, waits for any in-flight `ProviderSyncHost` refresh task to finish, and only
    /// then invokes `ProviderSyncHost.signedOut()` so no refresh can re-install files or keys afterward.
    /// An unlock or enrolment asked for while this runs is refused.
    public func signOut(revoked: Bool = false) async throws {
        signOutsPending += 1
        defer { signOutsPending -= 1 }
        lockGeneration &+= 1
        wipeActiveRootKey()
        rotatedKey = nil
        lastActivityAt = nil
        for handler in onLockHandlers {
            handler()
        }
        phase = revoked ? .revoked : .unpaired
        let previous = inFlightSyncTask
        let failureBox = SyncFailureBox()
        let task = Task { @MainActor in
            await previous?.value
            do {
                if let syncHost = self.syncHost {
                    self.lastIdentitySyncOutcome = try await syncHost.signedOut()
                } else {
                    try self.rootKeys.discardKeys(for: self.vaultURL)
                    if let vaultURL = self.vaultURL, FileManager.default.fileExists(atPath: vaultURL.path) {
                        try FileManager.default.removeItem(at: vaultURL)
                    }
                }
            } catch {
                failureBox.set(error)
            }
            self.storedKeyChanges += 1
        }
        inFlightSyncTask = task
        await task.value
        if let failure = failureBox.error { throw failure }
    }

    /// True when a sign-out could not take the account's names out of AutoFill and they can still be offered. A store
    /// that is switched off offers none and cannot be cleared, so it does not count.
    func autoFillNamesRemain() async -> Bool {
        guard syncHost != nil, case .failed? = lastIdentitySyncOutcome else { return false }
        return await identityStore.isEnabled()
    }

    /// Replaces a stored key, never leaving a stale one: a replacement that fails turns device unlock off. Throws only
    /// when the old key could not be removed either.
    private func renewStoredKey(_ rootKey: Data, restore: Bool) throws {
        guard !turnedOff, restore || rootKeys.isStored(for: vaultURL) else { return }
        defer { storedKeyChanges += 1 }
        do {
            try rootKeys.store(rootKey)
            UnownedKeys.mark(false, vaultURL)
        } catch {
            try? rootKeys.discardKeys(for: vaultURL)
            if rootKeys.exists() { throw error }
            lastError = "\(biometryKind.systemName) unlock was turned off. Turn it on again."
        }
    }

    /// Runs `operation` after the refreshes, locks and sign-outs asked for before it.
    private func inOrder(_ operation: @escaping @MainActor () throws -> Void) async throws {
        let previous = inFlightSyncTask
        let failureBox = SyncFailureBox()
        let task = Task { @MainActor in
            await previous?.value
            do { try operation() } catch { failureBox.set(error) }
        }
        inFlightSyncTask = task
        await task.value
        if let failure = failureBox.error { throw failure }
    }

    // MARK: Serialized ProviderSyncHost Coordination

    private func runSerializedRefresh(
        expectedGeneration: UInt64,
        _ operation: @escaping @Sendable () async throws -> IdentitySyncOutcome
    ) async throws -> IdentitySyncOutcome? {
        let previous = inFlightSyncTask
        let outcomeBox = SyncOutcomeBox()
        let task = Task { @MainActor in
            await previous?.value
            guard self.lockGeneration == expectedGeneration else { return }
            do {
                let outcome = try await operation()
                outcomeBox.set(.success(outcome))
                if self.lockGeneration == expectedGeneration {
                    self.lastIdentitySyncOutcome = outcome
                }
            } catch {
                outcomeBox.set(.failure(error))
            }
        }
        inFlightSyncTask = task
        await task.value
        return try outcomeBox.take()
    }

    @discardableResult
    private func enqueueSyncHostLock() -> Task<Void, Never> {
        let previous = inFlightSyncTask
        let task = Task { @MainActor in
            await previous?.value
            if let syncHost = self.syncHost {
                self.lastIdentitySyncOutcome = await syncHost.vaultLocked()
            }
        }
        inFlightSyncTask = task
        return task
    }

    @discardableResult
    private func enqueueSyncHostInvalidated() -> Task<Void, Never> {
        let previous = inFlightSyncTask
        let task = Task { @MainActor in
            await previous?.value
            if let syncHost = self.syncHost {
                self.lastIdentitySyncOutcome = await syncHost.rootKeyInvalidated()
            }
        }
        inFlightSyncTask = task
        return task
    }

    /// Asking for the key again ends the open session first, so a refused or cancelled prompt leaves no key behind.
    private func lockIfOpen() {
        guard isUnlocked else { return }
        beginLockTransition()
        _ = enqueueSyncHostLock()
    }

    private func beginLockTransition() {
        lockGeneration &+= 1
        wipeActiveRootKey()
        lastActivityAt = nil
        for handler in onLockHandlers {
            handler()
        }
        if phase != .unpaired && phase != .biometricsInvalidated && phase != .revoked {
            phase = .locked
        }
    }

    private func fail(_ failure: VaultUnlockFailure) {
        unlockFailure = failure
        lastError = failure.words
    }

    private func wipeActiveRootKey() {
        if let count = activeRootKey?.count {
            activeRootKey?.resetBytes(in: 0..<count)
        }
        activeRootKey = nil
    }

    private func zeroizeOptional(_ data: inout Data?) {
        if let count = data?.count {
            data?.resetBytes(in: 0..<count)
        }
        data = nil
    }
}

/// A copy of the root key for one refresh. Its bytes are zeroed when the refresh lets go of it.
private final class WipedKey: @unchecked Sendable {
    private(set) var bytes: Data

    init?(_ key: Data?) {
        guard let key else { return nil }
        bytes = key.withUnsafeBytes { Data($0) }
    }

    deinit { bytes.resetBytes(in: 0..<bytes.count) }
}

private final class SyncOutcomeBox: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<IdentitySyncOutcome, Error>?

    func set(_ value: Result<IdentitySyncOutcome, Error>) {
        lock.lock(); defer { lock.unlock() }
        result = value
    }

    func take() throws -> IdentitySyncOutcome? {
        lock.lock(); defer { lock.unlock() }
        guard let result else { return nil }
        return try result.get()
    }
}

private final class SyncFailureBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Error?

    var error: Error? {
        lock.lock(); defer { lock.unlock() }
        return stored
    }

    func set(_ value: Error) {
        lock.lock(); defer { lock.unlock() }
        stored = value
    }
}
#endif
