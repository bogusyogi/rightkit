import Foundation

// The host's side of the vault copy: put the sealed vault file in the App Group container and the root key in the Keychain,
// or take both away. The host is the only writer of the file. It writes atomically (a temporary file renamed over the old
// one), so the extension, which only reads, sees the whole old file or the whole new one and needs no lock.

public enum EnrollmentError: Error, Equatable, Sendable {
    /// The shared container is not available: the App Group entitlement or the group id is wrong.
    case containerUnavailable
    /// The root-key store binds the key less tightly than the caller required.
    case protectionTooWeak(have: RootKeyProtection, need: RootKeyProtection)
    case writeFailed
}

public struct VaultCopyEnrollment: Sendable {
    private let vaultURL: URL?
    private let rootKeys: RootKeyStore
    private let minimumProtection: RootKeyProtection

    /// `minimumProtection` defaults to `.biometryCurrentSet`, so a store that cannot give it refuses to enrol. Pass
    /// `.userPresenceWithBiometricGate` only as a deliberate, reviewed choice at the call site.
    public init(configuration: ProviderConfiguration, rootKeys: RootKeyStore,
                minimumProtection: RootKeyProtection = .biometryCurrentSet) {
        self.init(vaultURL: configuration.vaultFileURL(), rootKeys: rootKeys, minimumProtection: minimumProtection)
    }

    /// For tests: the vault file's place without an App Group container.
    init(vaultURL: URL?, rootKeys: RootKeyStore, minimumProtection: RootKeyProtection = .biometryCurrentSet) {
        self.vaultURL = vaultURL
        self.rootKeys = rootKeys
        self.minimumProtection = minimumProtection
    }

    /// Writes the sealed vault file, then stores the root key. Nothing is stored unless the protection is strong enough.
    /// A reader that finds the file without the key, or the key without the file, answers "not enrolled", never a fill.
    public func install(sealedVault: Data, rootKey: Data) throws {
        guard rootKeys.protection >= minimumProtection else {
            throw EnrollmentError.protectionTooWeak(have: rootKeys.protection, need: minimumProtection)
        }
        guard let url = vaultURL else { throw EnrollmentError.containerUnavailable }
        do {
            var options: Data.WritingOptions = [.atomic]
            #if os(iOS)
            options.insert(.completeFileProtectionUntilFirstUserAuthentication)
            #endif
            try sealedVault.write(to: url, options: options)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var mutable = url
            try mutable.setResourceValues(values)
        } catch {
            throw EnrollmentError.writeFailed
        }
        try rootKeys.store(rootKey)
    }

    /// Takes the vault copy and the key away (sign-out, removal of the account from this device). Both steps are always
    /// attempted, the key first, so a failure of one never leaves the other behind. The first failure is thrown after both.
    public func remove() throws {
        var failure: Error?
        do {
            try rootKeys.remove()
        } catch {
            failure = error
        }
        if let url = vaultURL {
            if FileManager.default.fileExists(atPath: url.path) {
                do {
                    try FileManager.default.removeItem(at: url)
                } catch {
                    if failure == nil { failure = EnrollmentError.writeFailed }
                }
            }
        } else if failure == nil {
            failure = EnrollmentError.containerUnavailable
        }
        if let failure { throw failure }
    }
}
