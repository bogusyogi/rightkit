import Foundation

// The host's side of the vault copy: put the sealed vault file in the App Group container, keep a stored root key current,
// or take both away. A key is stored for the first time only by `VaultSessionLockController.turnOnDeviceUnlock`. The host is the only writer of the file. It writes atomically (a temporary file renamed over the old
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
    private let indexURL: URL?
    private let rootKeys: RootKeyStore
    private let minimumProtection: RootKeyProtection

    /// `minimumProtection` defaults to `.biometryCurrentSet`, so a store that cannot give it refuses to enrol. Pass
    /// `.userPresenceWithBiometricGate` only as a deliberate, reviewed choice at the call site.
    public init(configuration: ProviderConfiguration, rootKeys: RootKeyStore,
                minimumProtection: RootKeyProtection = .biometryCurrentSet) {
        self.init(vaultURL: configuration.vaultFileURL(),
                  indexURL: configuration.indexFileURL(),
                  rootKeys: rootKeys,
                  minimumProtection: minimumProtection)
    }

    /// For tests: the vault file's place without an App Group container.
    init(vaultURL: URL?, indexURL: URL? = nil, rootKeys: RootKeyStore,
         minimumProtection: RootKeyProtection = .biometryCurrentSet) {
        self.vaultURL = vaultURL
        self.indexURL = indexURL
        self.rootKeys = rootKeys
        self.minimumProtection = minimumProtection
    }

    /// Writes the sealed vault file, then replaces the stored root key if there is one. It never stores a first key. Where
    /// no vault of the same account was here, a stored key is nobody's and is removed.
    /// Nothing is written unless the protection is strong enough. A replacement that fails leaves no key.
    public func install(sealedVault: Data, rootKey: Data) throws {
        try install(sealedVault: sealedVault, rootKey: rootKey, sealedIndex: nil, indexKey: nil)
    }

    /// Atomically writes the sealed vault copy and optional paired encrypted chooser index, then, only when a root key
    /// is already stored, replaces it (and the optional independently provisioned chooser index key).
    public func install(sealedVault: Data, rootKey: Data, sealedIndex: Data?, indexKey: Data?) throws {
        guard rootKeys.protection >= minimumProtection else {
            throw EnrollmentError.protectionTooWeak(have: rootKeys.protection, need: minimumProtection)
        }
        guard let url = vaultURL else { throw EnrollmentError.containerUnavailable }
        if !VaultAccount.isKept(at: url, by: sealedVault) { try? rootKeys.discardKeys(for: url) }
        try writeProtectedFile(sealedVault, to: url)
        if let sealedIndex, let indexKey {
            guard let indexURL else { throw EnrollmentError.containerUnavailable }
            guard let chooserStore = rootKeys as? ChooserKeySessionStore else {
                throw ProviderError.failed("the key store cannot hold a chooser index key")
            }
            try writeProtectedFile(sealedIndex, to: indexURL)
            guard rootKeys.isStored(for: url) else { return }
            do {
                try chooserStore.storeIndexKey(indexKey)
            } catch {
                try? rootKeys.removeKeys()
                throw error
            }
        }
        guard rootKeys.isStored(for: url) else { return }
        do {
            try rootKeys.store(rootKey)
        } catch {
            try? rootKeys.removeKeys()
            throw error
        }
    }

    /// Takes the vault copy, optional chooser index, and keys away (sign-out, removal of the account from this device).
    /// All steps are always attempted, keys first, so a failure of one never leaves another behind. The first failure is thrown.
    public func remove() throws {
        var failure: Error?
        do {
            try rootKeys.discardKeys(for: vaultURL)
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
        if let indexURL, FileManager.default.fileExists(atPath: indexURL.path) {
            do {
                try FileManager.default.removeItem(at: indexURL)
            } catch {
                if failure == nil { failure = EnrollmentError.writeFailed }
            }
        }
        if let failure { throw failure }
    }

    private func writeProtectedFile(_ data: Data, to url: URL) throws {
        do {
            var options: Data.WritingOptions = [.atomic]
            #if os(iOS)
            options.insert(.completeFileProtectionUntilFirstUserAuthentication)
            #endif
            try data.write(to: url, options: options)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var mutable = url
            try mutable.setResourceValues(values)
        } catch {
            throw EnrollmentError.writeFailed
        }
    }
}
