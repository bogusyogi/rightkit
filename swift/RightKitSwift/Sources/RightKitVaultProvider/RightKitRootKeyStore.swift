#if canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import LocalAuthentication
import RightKitCredentials
import Security

// The root key in the Keychain, behind the person's biometry. Keychain access goes through RightKitCredentials
// (os-credential-store), not through SecItem calls written here.

/// `RootKeyStore` over RightKitCredentials' `SecretsStore`.
public struct RightKitRootKeyStore: RootKeyStore {
    private let secrets: SecretsStore
    private let account: String

    /// The item is presence-gated (biometry, or the device passcode), and `read` evaluates a biometrics-only policy first,
    /// so a person without Face ID or Touch ID cannot read it.
    public let protection: RootKeyProtection = .userPresenceWithBiometricGate

    public init(configuration: ProviderConfiguration) throws {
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
    }

    public func store(_ key: Data) throws {
        guard key.count == 32 else { throw ProviderError.failed("the root key is not 32 bytes") }
        do {
            try secrets.set(account, key, requiringPresence: true, accessibility: .whenPasscodeSetThisDeviceOnly)
        } catch {
            throw ProviderError.failed("the root key could not be stored")
        }
    }

    public func read(reason: String) async throws -> Data {
        let context = OwnerKey.makeContext(reason: reason, reuseDuration: 0)
        let policy = LAPolicy.deviceOwnerAuthenticationWithBiometrics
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

    public func exists() -> Bool {
        (try? secrets.exists(account)) ?? false
    }

    public func remove() throws {
        do {
            _ = try secrets.delete(account)
        } catch {
            throw ProviderError.failed("the root key could not be removed")
        }
    }
}
#endif
