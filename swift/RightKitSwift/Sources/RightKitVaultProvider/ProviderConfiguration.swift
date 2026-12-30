import Foundation

/// What names a provider's identity on the device. The host supplies the values; they must be identical to the entitlements
/// of the app and of the extension. A mismatch fails closed (the extension cannot open the container or read the Keychain
/// item).
public struct ProviderConfiguration: Sendable {
    /// The App Group the host app and the extension share.
    public var appGroupID: String
    /// The Keychain access group of the root-key item, the resolved form of the `keychain-access-groups` entitlement.
    public var keychainAccessGroup: String
    /// Keychain service name of the root-key item.
    public var rootKeyNamespace: String
    /// Keychain account name of the root-key item.
    public var rootKeyAccount: String
    /// File name of the sealed vault copy inside the App Group container.
    public var vaultFileName: String
    /// File name of the paired encrypted chooser index inside the App Group container.
    public var indexFileName: String
    /// Keychain account name of the independently provisioned chooser index key.
    public var indexKeyAccount: String
    public var identityClearPolicy: IdentityClearPolicy
    /// How the root key is bound to the person. `.userPresenceWithBiometricGate` allows the device passcode when Face ID
    /// or Touch ID is not available.
    public var rootKeyProtection: RootKeyProtection

    public init(appGroupID: String, keychainAccessGroup: String, rootKeyNamespace: String, rootKeyAccount: String,
                vaultFileName: String,
                indexFileName: String = "autofill-chooser.rkidx",
                indexKeyAccount: String = "vault-chooser-index-key",
                identityClearPolicy: IdentityClearPolicy = .onSignOutOnly,
                rootKeyProtection: RootKeyProtection = .biometryCurrentSet) {
        self.rootKeyProtection = rootKeyProtection
        self.appGroupID = appGroupID
        self.keychainAccessGroup = keychainAccessGroup
        self.rootKeyNamespace = rootKeyNamespace
        self.rootKeyAccount = rootKeyAccount
        self.vaultFileName = vaultFileName
        self.indexFileName = indexFileName
        self.indexKeyAccount = indexKeyAccount
        self.identityClearPolicy = identityClearPolicy
    }

    /// The vault copy inside the App Group container, or nil when the container is not available (the entitlement or the
    /// group id is wrong). Never falls back to another directory: a copy outside the group would not be the one the app wrote.
    public func vaultFileURL() -> URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroupID)?
            .appendingPathComponent(vaultFileName, isDirectory: false)
    }

    /// The paired encrypted chooser index inside the App Group container, or nil when the container is unavailable.
    public func indexFileURL() -> URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroupID)?
            .appendingPathComponent(indexFileName, isDirectory: false)
    }
}
