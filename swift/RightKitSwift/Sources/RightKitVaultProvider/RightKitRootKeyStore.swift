#if canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import LocalAuthentication
import RightKitCredentials
import Security

// The root key in the Keychain, behind the person's biometry. Keychain access goes through RightKitCredentials
// (os-credential-store), not through SecItem calls written here.

/// `RootKeyStore` & `ChooserKeySessionStore` over RightKitCredentials' `SecretsStore`.
///
/// Defaults to `.biometryCurrentSet` (real Keychain `.biometryCurrentSet` access control, so adding or
/// removing a face or finger invalidates the stored key). Callers that explicitly target a device or
/// policy allowing passcode fallback behind a biometrics-only `LAContext` gate may pass
/// `desiredProtection: .userPresenceWithBiometricGate` (or set it on the configuration): the device passcode then works.
public struct RightKitRootKeyStore: ChooserKeySessionStore {
    private let secrets: SecretsStore
    private let account: String
    private let indexAccount: String

    /// The protection level enforced by this store's Keychain access control policy.
    public let protection: RootKeyProtection

    private var presencePolicy: SecretsPresencePolicy {
        switch protection {
        case .biometryCurrentSet: return .biometryCurrentSet
        case .userPresenceWithBiometricGate: return .userPresence
        }
    }

    public init(configuration: ProviderConfiguration,
                desiredProtection: RootKeyProtection? = nil) throws {
        // `.deny`: when a guard variable trips, every call throws. The in-memory fallback must never stand in for the
        // Keychain here: a key that vanishes with the process would look like "not enrolled" and hide a misconfiguration.
        let store = try SecretsStore(
            namespace: configuration.rootKeyNamespace,
            accessGroup: configuration.keychainAccessGroup,
            guardMode: .deny
        )
        guard store.isDurable else { throw ProviderError.failed("the Keychain is not available") }
        self.secrets = store
        self.account = configuration.rootKeyAccount
        self.indexAccount = configuration.indexKeyAccount
        self.protection = desiredProtection ?? configuration.rootKeyProtection
    }

    public func store(_ key: Data) throws {
        guard key.count == 32 else { throw ProviderError.failed("the root key is not 32 bytes") }
        do {
            try secrets.set(account, key, policy: presencePolicy, accessibility: .whenPasscodeSetThisDeviceOnly)
        } catch {
            throw ProviderError.failed("the root key could not be stored")
        }
    }

    public func storeIndexKey(_ key: Data) throws {
        guard key.count == 32 else { throw ProviderError.failed("the index key is not 32 bytes") }
        do {
            try secrets.set(indexAccount, key, policy: presencePolicy, accessibility: .whenPasscodeSetThisDeviceOnly)
        } catch {
            throw ProviderError.failed("the index key could not be stored")
        }
    }

    public func read(reason: String) async throws -> Data {
        let context = try await evaluateFreshBiometry(reason: reason)
        return try readKey(account: account, context: context)
    }

    public func readVaultAndIndexKeys(reason: String) async throws -> (vaultKey: Data, indexKey: Data) {
        let context = try await evaluateFreshBiometry(reason: reason)
        var vaultKey = try readKey(account: account, context: context)
        do {
            let indexKey = try readKey(account: indexAccount, context: context)
            return (vaultKey: vaultKey, indexKey: indexKey)
        } catch {
            vaultKey.resetBytes(in: 0..<vaultKey.count)
            throw error
        }
    }

    public func exists() -> Bool {
        (try? secrets.exists(account)) ?? false
    }

    public func indexKeyExists() -> Bool {
        (try? secrets.exists(indexAccount)) ?? false
    }

    public func remove() throws {
        do {
            _ = try secrets.delete(account)
        } catch {
            throw ProviderError.failed("the root key could not be removed")
        }
    }

    public func removeIndexKey() throws {
        do {
            _ = try secrets.delete(indexAccount)
        } catch {
            throw ProviderError.failed("the index key could not be removed")
        }
    }

    private func evaluateFreshBiometry(reason: String) async throws -> LAContext {
        let context = OwnerKey.makeContext(reason: reason, reuseDuration: 0)
        // `.userPresenceWithBiometricGate` lets the system offer the device passcode after, or without, Face ID or Touch ID.
        let policy: LAPolicy = protection == .biometryCurrentSet
            ? .deviceOwnerAuthenticationWithBiometrics
            : .deviceOwnerAuthentication
        var probe: NSError?
        guard context.canEvaluatePolicy(policy, error: &probe) else { throw ProviderError.verificationFailed }
        do {
            guard try await context.evaluatePolicy(policy, localizedReason: reason) else {
                throw ProviderError.verificationFailed
            }
        } catch let failure as LAError {
            switch failure.code {
            case .userCancel, .appCancel, .systemCancel: throw ProviderError.userCancelled
            default: throw ProviderError.verificationFailed
            }
        }
        return context
    }

    private func readKey(account: String, context: LAContext) throws -> Data {
        do {
            guard let key = try secrets.get(account, context: context), key.count == 32 else {
                throw ProviderError.needsApp(.notEnrolled)
            }
            return key
        } catch let failure as SecretsError {
            if case .keychain(let status) = failure {
                if status == errSecUserCanceled { throw ProviderError.userCancelled }
                // An item made with `.biometryCurrentSet` answers like this once the enrolled biometry changed.
                if status == errSecAuthFailed { throw ProviderError.needsApp(.biometricsChanged) }
            }
            throw ProviderError.failed("the root key could not be read")
        }
    }
}
#endif
