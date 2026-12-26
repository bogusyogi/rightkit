#if canImport(CryptoKit) && canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import LocalAuthentication
import RightKitCredentials

/// The phone's owner-presence approval key, and the admin passwords saved beside it. The app
/// names its own keychain tag, password namespace and defaults prefix; nothing product-specific
/// is written here.
public struct ApprovalKeyStore: Sendable {
    public enum Failure: Error, Equatable, Sendable {
        case unavailable, notEnrolled, cancelled, failed
    }

    private let owner: OwnerKey
    private let passwordNamespace: String
    private let rememberKeyPrefix: String
    private let failureText: @Sendable (Failure) -> String

    /// - Parameters:
    ///   - applicationTag: names the permanent key in the keychain.
    ///   - passwordNamespace: the keychain namespace for saved admin passwords.
    ///   - rememberKeyPrefix: prefixes the per-computer defaults key that records "remember the password".
    ///   - failureText: the words for a failure of the key.
    public init(
        applicationTag: Data, passwordNamespace: String, rememberKeyPrefix: String,
        failureText: @escaping @Sendable (Failure) -> String
    ) {
        owner = OwnerKey(
            storage: .permanentKey(applicationTag: applicationTag), policy: .userPresence,
            accessibility: .whenPasscodeSetThisDeviceOnly)
        self.passwordNamespace = passwordNamespace
        self.rememberKeyPrefix = rememberKeyPrefix
        self.failureText = failureText
    }

    public var isEnrolled: Bool { owner.isEnrolled }

    /// The words for a failure of the key itself, or nil when the error is not one.
    public func failureMessage(for error: any Error) -> String? { (error as? Failure).map(failureText) }

    /// Replaces any key on this device with a new one and returns its public key.
    @discardableResult
    public func enrol() throws -> Data {
        do {
            try owner.delete()
            return try owner.publicKey(context: LAContext())
        } catch {
            throw Failure.unavailable
        }
    }

    public func remove() {
        try? owner.delete()
    }

    public func publicKeyData() throws -> Data {
        guard let key = owner.enrolledPublicKey() else { throw Failure.notEnrolled }
        return key
    }

    public func keyID(of publicKey: Data) -> String {
        OwnerKey.keyId(of: publicKey)
    }

    public func fingerprint(of publicKey: Data) -> String {
        let id = keyID(of: publicKey)
        return stride(from: 0, to: id.count, by: 4).map { start in
            let from = id.index(id.startIndex, offsetBy: start)
            return String(id[from..<id.index(from, offsetBy: 4)])
        }.joined(separator: " ")
    }

    public func context(reason: String) -> LAContext {
        OwnerKey.makeContext(reason: reason, reuseDuration: 0)
    }

    public func sign(_ message: Data, context: LAContext) async throws -> Data {
        nonisolated(unsafe) let context = context
        let owner = self.owner
        return try await Task.detached(priority: .userInitiated) {
            guard owner.isEnrolled else { throw ApprovalKeyStore.Failure.notEnrolled }
            do {
                return try owner.signDER(message, context: context)
            } catch OwnerKey.Failure.cancelled {
                throw ApprovalKeyStore.Failure.cancelled
            } catch {
                throw ApprovalKeyStore.Failure.failed
            }
        }.value
    }

    /// Signs after the owner confirms, showing `reason` in the system prompt.
    public func sign(_ message: Data, reason: String) async throws -> Data {
        try await sign(message, context: context(reason: reason))
    }

    public func remembers(computer: String) -> Bool {
        UserDefaults.standard.bool(forKey: rememberKeyPrefix + computer)
    }

    /// Turning it off deletes the saved password; it stays on while that password is still stored.
    public func setRemembers(_ on: Bool, computer: String) {
        if !on { forgetPassword(computer: computer) }
        UserDefaults.standard.set(on || hasSavedPassword(computer: computer), forKey: rememberKeyPrefix + computer)
    }

    private func passwords() throws -> SecretsStore {
        try SecretsStore(namespace: passwordNamespace)
    }

    public func hasSavedPassword(computer: String) -> Bool {
        (try? passwords().exists(computer)) == true
    }

    public func savePassword(_ password: Data, computer: String) throws {
        do {
            try passwords().set(computer, password, requiringPresence: true)
        } catch {
            throw Failure.failed
        }
    }

    public func savedPassword(computer: String, context: LAContext) async -> Data? {
        nonisolated(unsafe) let context = context
        let namespace = passwordNamespace
        return await Task.detached(priority: .userInitiated) {
            try? SecretsStore(namespace: namespace).get(computer, context: context)
        }.value
    }

    public func forgetPassword(computer: String) {
        _ = try? passwords().delete(computer)
    }
}
#endif
