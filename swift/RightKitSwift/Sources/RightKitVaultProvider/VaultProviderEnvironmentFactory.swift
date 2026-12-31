#if canImport(AuthenticationServices) && canImport(LocalAuthentication) && !os(watchOS)
import Foundation
import RightKitEngineClient

/// Where a Mac's running engine is, for a host that signs passkeys through it and falls back to the vault copy.
public struct VaultProviderEngine: Sendable {
    public let stateDirectory: URL
    public let executable: URL
    /// The passkey service's app label.
    public let app: String
    public let engineName: String

    public init(stateDirectory: URL, executable: URL, app: String, engineName: String) {
        self.stateDirectory = stateDirectory
        self.executable = executable
        self.app = app
        self.engineName = engineName
    }
}

@available(iOS 17.0, macOS 14.0, *)
public extension ProviderEnvironment {
    /// The environment of a credential provider extension over the vault copy in the App Group. With `engine` (macOS only;
    /// ignored elsewhere) passkeys go to the running engine when it answers, else to the vault copy; the engine's prompts use
    /// the same words as the vault copy's. nil when the App Group or the Keychain is not available. With `deviceKeys` (iOS
    /// only) the extension syncs by itself: it fetches while the person is verified, and sends what it saves.
    static func vaultCopy<Library: VaultCopyLibrary>(configuration: ProviderConfiguration, library: Library,
                                                     reasons: VaultCopyReasons = VaultCopyReasons(),
                                                     engine: VaultProviderEngine? = nil,
                                                     deviceKeys: (any VaultDeviceKeyPersistence)? = nil) -> ProviderEnvironment? {
        guard let vaultURL = configuration.vaultFileURL(),
              let rootKeys = try? RightKitRootKeyStore(configuration: configuration)
        else { return nil }
        let indexURL = configuration.indexFileURL().flatMap { url in
            FileManager.default.fileExists(atPath: url.path) && rootKeys.indexKeyExists() ? url : nil
        }
        return vaultCopy(library: library, vaultURL: vaultURL, rootKeys: rootKeys, reasons: reasons,
                         identityStore: ASIdentityStoreClient(), clearPolicy: configuration.identityClearPolicy,
                         engine: engine, indexURL: indexURL, chooserKeys: indexURL != nil ? rootKeys : nil,
                         vaultSync: autoFillSync(library: library, vaultURL: vaultURL, deviceKeys: deviceKeys,
                                                 appGroupID: configuration.appGroupID))
    }

    /// Only where the file is this device's own vault: a Mac's engine syncs, and its copy is not a vault of its own.
    private static func autoFillSync<Library: VaultCopyLibrary>(library: Library, vaultURL: URL,
                                                                deviceKeys: (any VaultDeviceKeyPersistence)?,
                                                                appGroupID: String) -> VaultAutoFillSync? {
        #if os(iOS)
        guard let deviceKeys, let phone = library as? any PhoneVaultLibrary,
              let shared = UserDefaults(suiteName: appGroupID) else { return nil }
        return VaultAutoFillSync(library: phone, vaultURL: vaultURL, deviceKeys: deviceKeys, shared: shared)
        #else
        return nil
        #endif
    }

    internal static func vaultCopy<Library: VaultCopyLibrary>(library: Library, vaultURL: URL, rootKeys: RootKeyStore,
                                                              reasons: VaultCopyReasons,
                                                              identityStore: IdentityStoreClient,
                                                              clearPolicy: IdentityClearPolicy,
                                                              engine: VaultProviderEngine?,
                                                              indexURL: URL? = nil,
                                                              chooserKeys: ChooserKeySessionStore? = nil,
                                                              vaultSync: VaultAutoFillSync? = nil) -> ProviderEnvironment {
        #if os(iOS)
        let writesInPlace = true
        #else
        let writesInPlace = false
        #endif
        var backend: CredentialBackend = VaultCopyBackend(library: library, vaultURL: vaultURL, rootKeys: rootKeys,
                                                          reasons: reasons, indexURL: indexURL, chooserKeys: chooserKeys,
                                                          writes: writesInPlace, sync: vaultSync)
        #if os(macOS)
        if let engine {
            let connection = MacEngineConnection.makeAttachedEngine(
                stateDirectory: engine.stateDirectory,
                engineExecutable: engine.executable,
                app: engine.app,
                engineName: engine.engineName
            )
            let viaEngine = EnginePasskeyBackend(
                configuration: EnginePasskeyConfiguration(signInReason: reasons.signIn,
                                                          createReason: reasons.createPasskey),
                transport: EngineClientTransport(client: connection),
                verifier: LocalAuthenticationVerifier()
            )
            backend = FallbackBackend(primary: viaEngine, fallback: backend)
        }
        #endif
        // The extension never reads the vault to list identities on its own; it only forgets a stale one. The host app owns
        // the sync, so the source here is given no key.
        let sync = IdentitySyncCoordinator(
            source: VaultCopyIdentitySource(library: library, vaultURL: vaultURL,
                                            rootKey: { throw ProviderError.needsApp(.notEnrolled) }),
            store: identityStore,
            clearPolicy: clearPolicy
        )
        var signals: PasskeySignalQueue?
        if let phone = library as? any PhoneVaultLibrary {
            signals = PasskeySignalQueue(library: phone, vaultURL: vaultURL)
        }
        return ProviderEnvironment(backend: backend, identitySync: sync, signals: signals, vaultSync: vaultSync)
    }
}
#endif
