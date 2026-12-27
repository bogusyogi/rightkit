#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

/// Session lifecycle phase for a native Apple vault host app.
public enum VaultSessionPhase: Equatable, Sendable {
    /// No local vault copy or root key is enrolled on this device yet (show Pairing / Recovery / Enrol).
    case unpaired
    /// Enrolled on this device, currently locked; no root key is held in memory.
    case locked
    /// Biometric or passphrase unlock is actively in flight.
    case unlocking
    /// Vault is unlocked for the active foreground session.
    case unlocked(unlockedAt: Date)
    /// The enrolled biometric set changed (`.biometryCurrentSet` invalidated the Keychain item);
    /// re-enrolment with password + Secret Key or Recovery Kit is required.
    case biometricsInvalidated
    /// The device was revoked from the account roster; local state has been cleared.
    case revoked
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
    public private(set) var lastIdentitySyncOutcome: IdentitySyncOutcome?
    public var backgroundGraceSeconds: TimeInterval
    public var inactivityTimeoutSeconds: TimeInterval

    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let rootKeys: RootKeyStore
    @ObservationIgnored private let syncHost: ProviderSyncHost?
    @ObservationIgnored private let identityStore: IdentityStoreClient
    @ObservationIgnored private let enrolLibrary: (any VaultCopyEnrolLibrary)?
    @ObservationIgnored private let now: @Sendable () -> Date
    @ObservationIgnored private var activeRootKey: Data?
    @ObservationIgnored private var backgroundedAt: Date?
    @ObservationIgnored private var lastActivityAt: Date?
    @ObservationIgnored private var onLockHandlers: [@MainActor () -> Void] = []

    public init(
        vaultURL: URL?,
        rootKeys: RootKeyStore,
        syncHost: ProviderSyncHost?,
        identityStore: IdentityStoreClient = ASIdentityStoreClient(),
        enrolLibrary: (any VaultCopyEnrolLibrary)? = nil,
        backgroundGraceSeconds: TimeInterval = 15,
        inactivityTimeoutSeconds: TimeInterval = 300,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.syncHost = syncHost
        self.identityStore = identityStore
        self.enrolLibrary = enrolLibrary
        self.backgroundGraceSeconds = backgroundGraceSeconds
        self.inactivityTimeoutSeconds = inactivityTimeoutSeconds
        self.now = now
        let hasCopy = vaultURL.map { FileManager.default.fileExists(atPath: $0.path) } ?? false
        self.phase = (hasCopy && rootKeys.exists()) ? .locked : .unpaired
    }

    public var isUnlocked: Bool {
        if case .unlocked = phase { return true }
        return false
    }

    public var rootKeyProtection: RootKeyProtection {
        rootKeys.protection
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
        if hasCopy && rootKeys.exists() {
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
        if backgroundGraceSeconds <= 0 && isUnlocked {
            Task { await self.lock() }
        }
    }

    /// Call when the scene becomes active. Locks if background grace or inactivity timeout elapsed.
    @discardableResult
    public func didBecomeActive() async -> Bool {
        let current = now()
        defer { backgroundedAt = nil }
        await refreshAutoFillState()
        guard isUnlocked else { return false }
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
        guard now().timeIntervalSince(active) >= inactivityTimeoutSeconds else { return false }
        await lock()
        return true
    }

    /// Unlocks the vault by reading the 32-byte Account Root Key from Keychain under fresh biometry.
    @discardableResult
    public func unlockWithBiometry(reason: String = "Unlock your vault") async -> Bool {
        guard !isAskingBiometry else { return false }
        guard let vaultURL, FileManager.default.fileExists(atPath: vaultURL.path), rootKeys.exists() else {
            phase = .unpaired
            lastError = "No enrolled vault found on this device."
            return false
        }
        isAskingBiometry = true
        phase = .unlocking
        lastError = nil
        defer { isAskingBiometry = false }
        do {
            let key = try await rootKeys.read(reason: reason)
            guard key.count == 32 else {
                phase = .locked
                lastError = "Invalid root key length."
                return false
            }
            setActiveRootKey(key)
            let timestamp = now()
            lastActivityAt = timestamp
            phase = .unlocked(unlockedAt: timestamp)
            if let syncHost, let sealed = try? Data(contentsOf: vaultURL) {
                lastIdentitySyncOutcome = try? await syncHost.vaultUnlocked(sealedVault: sealed, rootKey: key)
            }
            return true
        } catch let error as ProviderError {
            switch error {
            case .userCancelled:
                phase = .locked
                lastError = nil
            case .needsApp(.biometricsChanged):
                wipeActiveRootKey()
                phase = .biometricsInvalidated
                lastError = "Biometrics changed. Re-enrol with your password and Secret Key to re-enable biometric unlock."
                if let syncHost {
                    lastIdentitySyncOutcome = await syncHost.rootKeyInvalidated()
                }
            case .needsApp(.notEnrolled):
                wipeActiveRootKey()
                phase = .unpaired
                lastError = "Vault is not enrolled on this device."
            case .verificationFailed:
                phase = .locked
                lastError = "Biometric verification did not succeed."
            default:
                phase = .locked
                lastError = "Could not unlock the vault."
            }
            return false
        } catch {
            phase = .locked
            lastError = "Could not unlock the vault."
            return false
        }
    }

    /// Installs a sealed vault copy + 32-byte root key (from pairing, recovery, or re-enrolment),
    /// refreshes `ProviderSyncHost`, and enters the unlocked session.
    public func adoptEnrolledVault(sealedVault: Data, rootKey: Data) async throws {
        guard rootKey.count == 32 else { throw ProviderError.failed("root key must be 32 bytes") }
        lastError = nil
        if let syncHost {
            lastIdentitySyncOutcome = try await syncHost.vaultUnlocked(sealedVault: sealedVault, rootKey: rootKey)
        } else if let vaultURL {
            try sealedVault.write(to: vaultURL, options: .atomic)
            try rootKeys.store(rootKey)
        }
        setActiveRootKey(rootKey)
        let timestamp = now()
        lastActivityAt = timestamp
        phase = .unlocked(unlockedAt: timestamp)
    }

    /// Re-enrols an existing local vault copy after a biometric set change using password + Secret Key
    /// via `rkvp_vault_enrol` (host app only; never called from the extension).
    @discardableResult
    public func enrolWithPassphrase(password: String, secretKey: String) async -> Bool {
        guard let vaultURL, FileManager.default.fileExists(atPath: vaultURL.path) else {
            lastError = "No local vault file to enrol."
            return false
        }
        guard let enrolLibrary else {
            lastError = "Enrolment library is unavailable."
            return false
        }
        phase = .unlocking
        lastError = nil
        do {
            var key = try enrolLibrary.enrol(path: vaultURL.path, password: password, secretKey: secretKey)
            defer { key.resetBytes(in: 0..<key.count) }
            let sealed = try Data(contentsOf: vaultURL)
            try await adoptEnrolledVault(sealedVault: sealed, rootKey: key)
            return true
        } catch {
            phase = .biometricsInvalidated
            lastError = "Password or Secret Key did not unlock the vault."
            return false
        }
    }

    /// Hands a temporary copy of the unlocked session root key to `body` and zeroes the copy on exit.
    public func withActiveRootKey<T>(_ body: (Data) async throws -> T) async throws -> T {
        guard isUnlocked, let key = activeRootKey else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        recordUserActivity()
        var copy = key
        defer { copy.resetBytes(in: 0..<copy.count) }
        return try await body(copy)
    }

    /// Notifies `ProviderSyncHost` after a host-app write (new login or passkey) so `ASCredentialIdentityStore`
    /// atomically reflects the latest vault copy.
    public func notifyVaultMutated() async {
        guard let vaultURL, let syncHost, let key = activeRootKey,
              let sealed = try? Data(contentsOf: vaultURL) else { return }
        var copy = key
        defer { copy.resetBytes(in: 0..<copy.count) }
        lastIdentitySyncOutcome = try? await syncHost.itemSaved(sealedVault: sealed, rootKey: copy)
    }

    /// Immediately locks the session, zeroes in-memory key bytes, notifies listeners, and updates `ProviderSyncHost`.
    public func lock() async {
        wipeActiveRootKey()
        lastActivityAt = nil
        for handler in onLockHandlers {
            handler()
        }
        if phase != .unpaired && phase != .biometricsInvalidated && phase != .revoked {
            phase = .locked
        }
        if let syncHost {
            lastIdentitySyncOutcome = await syncHost.vaultLocked()
        }
    }

    /// Signs out of the account on this device: zeroes keys, removes the App Group copy and Keychain key,
    /// clears `ASCredentialIdentityStore`, and returns to `.unpaired` (or `.revoked` when `revoked` is true).
    public func signOut(revoked: Bool = false) async throws {
        wipeActiveRootKey()
        lastActivityAt = nil
        for handler in onLockHandlers {
            handler()
        }
        phase = revoked ? .revoked : .unpaired
        if let syncHost {
            lastIdentitySyncOutcome = try await syncHost.signedOut()
        } else {
            try rootKeys.remove()
            if let vaultURL, FileManager.default.fileExists(atPath: vaultURL.path) {
                try FileManager.default.removeItem(at: vaultURL)
            }
        }
    }

    private func setActiveRootKey(_ key: Data) {
        wipeActiveRootKey()
        activeRootKey = key
    }

    private func wipeActiveRootKey() {
        if var existing = activeRootKey {
            existing.resetBytes(in: 0..<existing.count)
        }
        activeRootKey = nil
    }
}
#endif
