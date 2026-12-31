#if canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import LocalAuthentication
import RightKitCredentials
import Security

// The root key in the Keychain, behind the person's biometry. Keychain access goes through RightKitCredentials
// (os-credential-store), not through SecItem calls written here.

/// The one prompt of a context, which may be withdrawn from another task: `invalidate` is safe to call from any thread.
private final class Withdrawable: @unchecked Sendable {
    let context: LAContext
    init(_ context: LAContext) { self.context = context }
}

/// `RootKeyStore` & `ChooserKeySessionStore` over RightKitCredentials' `SecretsStore`.
///
/// Defaults to `.biometryCurrentSet` (real Keychain `.biometryCurrentSet` access control, so adding or
/// removing a face or finger invalidates the stored key). `desiredProtection: .userPresenceWithBiometricGate` (or the
/// same on the configuration) asks for Face ID or Touch ID first and accepts the device passcode instead.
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
        try Task.checkCancellation()
        // A request that is ended takes its prompt down.
        let prompt = Withdrawable(context)
        do {
            let verified = try await withTaskCancellationHandler {
                try await prompt.context.evaluatePolicy(policy, localizedReason: reason)
            } onCancel: {
                prompt.context.invalidate()
            }
            try Task.checkCancellation()
            guard verified else { throw ProviderError.verificationFailed }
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
