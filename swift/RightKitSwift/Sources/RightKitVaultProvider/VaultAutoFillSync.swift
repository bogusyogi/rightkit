import Foundation

// The AutoFill extension's own sync, so that what another device saved is there when the person asks for it. It signs in
// and downloads while the person is being verified; what follows needs the key and takes only as long as opening the
// vault. Every rule is in Rust (`rightkit-vault-provider`, `phone::Runner::AutoFill`).

/// Where the app tells its extension which account and server the vault syncs with. Neither is a secret.
public struct VaultSyncAddress: Codable, Equatable, Sendable {
    public let account: String
    public let origin: String
    private static let key = "rightkit.vault.autofill.address"

    public init(account: String, origin: String) {
        self.account = account
        self.origin = origin
    }

    static func read(_ shared: UserDefaults) -> VaultSyncAddress? {
        shared.data(forKey: key).flatMap { try? JSONDecoder().decode(VaultSyncAddress.self, from: $0) }
    }

    func write(_ shared: UserDefaults) {
        guard Self.read(shared) != self, let data = try? JSONEncoder().encode(self) else { return }
        shared.set(data, forKey: Self.key)
    }

    static func remove(_ shared: UserDefaults) { shared.removeObject(forKey: key) }
}

public final class VaultAutoFillSync: @unchecked Sendable {
    private let library: any PhoneVaultLibrary
    private let vaultURL: URL
    private let deviceKeys: any VaultDeviceKeyPersistence
    private let shared: UserDefaults
    private let lock = NSLock()
    private var held: Data?
    private var preparing: Task<Void, Never>?
    private var fetching: Task<VaultIdentities?, Never>?

    /// `shared` is the App Group's store, where the app's `VaultPhoneSync` keeps the address.
    public init(library: any PhoneVaultLibrary, vaultURL: URL, deviceKeys: any VaultDeviceKeyPersistence,
                shared: UserDefaults) {
        self.library = library
        self.vaultURL = vaultURL
        self.deviceKeys = deviceKeys
        self.shared = shared
    }

    deinit { drop() }

    /// Starts the download. Call it as a request begins, before the person is verified.
    func prepare() {
        let task = Task.detached(priority: .userInitiated) { [self] in
            // The person is not verified yet, so not `request()`: that one reads the seed that opens what comes down.
            guard let address = VaultSyncAddress.read(shared), FileManager.default.fileExists(atPath: vaultURL.path),
                  let request = VaultEarlyRequest.make(vaultURL: vaultURL, account: address.account,
                                                       origin: address.origin, deviceKeys: deviceKeys),
                  !Task.isCancelled else { return }
            try? request.use(library.preparePhoneSync)
        }
        lock.withLock { preparing = task }
    }

    /// The key of the request being served, in a copy of its own, until `drop`.
    func hold(_ key: Data) {
        let copy = VaultSensitiveBytes.copyOwned(key)
        lock.withLock {
            VaultSensitiveBytes.zeroizeOptional(&held)
            held = copy
        }
        // The request may have ended between its last check and here, after its own `drop`.
        if Task.isCancelled { drop() }
    }

    func drop() {
        lock.withLock {
            VaultSensitiveBytes.zeroizeOptional(&held)
            preparing?.cancel()
            preparing = nil
            fetching?.cancel()
            fetching = nil
        }
        library.dropPreparedPhoneSync()
    }

    private func heldKey() -> Data? { lock.withLock { held.map(VaultSensitiveBytes.copyOwned) } }

    /// One pass, then the vault's list as it is now. nil when there was no key, no address or no answer.
    func newer() async -> VaultIdentities? {
        await lock.withLock { preparing }?.value
        let fetch = Task.detached(priority: .userInitiated) { [self] () -> VaultIdentities? in
            guard var key = heldKey() else { return nil }
            defer { VaultSensitiveBytes.zeroize(&key) }
            // `drop` ends it: a request that is over reads nothing more.
            guard pass(key), !Task.isCancelled else { return nil }
            return try? Self.listing(library, path: vaultURL.path, key: key)
        }
        // Without the key the request is over, and its `drop` came before there was something to end.
        let over = lock.withLock { () -> Bool in
            fetching = fetch
            return held == nil
        }
        if over { fetch.cancel() }
        let listing = await fetch.value
        return fetch.isCancelled ? nil : listing
    }

    /// Whether the account that is on this device now is still on it when asked later. A sign-out removes the address first.
    func signedInCheck() -> @Sendable () -> Bool {
        let address = VaultSyncAddress.read(shared)
        return { [self] in
            address != nil && VaultSyncAddress.read(shared) == address
                && FileManager.default.fileExists(atPath: vaultURL.path)
        }
    }

    /// Sends what this request wrote. The system may end the extension once it has its answer, so this asks for the time
    /// a pass takes; what is not sent goes with the next pass of the app or the extension.
    func send() {
        guard let key = heldKey() else { return }
        let sending = VaultOneUseKey(key)
        #if os(iOS)
        ProcessInfo.processInfo.performExpiringActivity(withReason: "Sending a saved item") { [self] expired in
            guard !expired else { return }
            sending.use { _ = pass($0) }
        }
        #else
        Task.detached { [self] in sending.use { _ = pass($0) } }
        #endif
    }

    private func pass(_ key: Data) -> Bool {
        guard let request = try? request() else { return false }
        guard var reply = try? request.use({ try library.syncPhoneVault(requestJSON: $0, key: key) }) else { return false }
        defer { VaultSensitiveBytes.zeroize(&reply) }
        return (try? JSONDecoder().decode(Reply.self, from: reply))?.code == "ok"
    }

    private struct Reply: Decodable { let code: String }

    private static func listing<L: PhoneVaultLibrary>(_ library: L, path: String, key: Data) throws -> VaultIdentities {
        let vault = try library.open(path: path, key: key)
        defer { library.close(vault) }
        var json = try library.identities(vault)
        defer { VaultSensitiveBytes.zeroize(&json) }
        return try VaultIdentities.decode(json)
    }

    /// nil while the app is signing out, is not set up, or has a recovery to finish, which only it can.
    private func request() throws -> VaultOneUseRequest? {
        guard let address = VaultSyncAddress.read(shared),
              FileManager.default.fileExists(atPath: vaultURL.path),
              let device = try deviceKeys.loadDeviceState(account: address.account),
              device.syncSnapshotJSON.isEmpty else { return nil }
        var fields: [String: Any] = [
            "vault_path": vaultURL.path,
            "state_path": vaultURL.appendingPathExtension("sync").path,
            "account": address.account,
            "origin": address.origin,
            "autofill": true,
            "sign_seed_b64": device.signSeed.base64EncodedString(),
        ]
        if !device.encSeed.isEmpty { fields["enc_seed_b64"] = device.encSeed.base64EncodedString() }
        return try VaultOneUseRequest(fields: fields)
    }
}

/// A key handed to one later step, and zeroed after it or when that step never comes.
private final class VaultOneUseKey: @unchecked Sendable {
    private var key: Data

    init(_ key: Data) { self.key = VaultSensitiveBytes.copyOwned(key) }

    deinit { VaultSensitiveBytes.zeroize(&key) }

    func use(_ step: (Data) -> Void) {
        defer { key.resetBytes(in: 0..<key.count) }
        step(key)
    }
}

/// What the person may sign in with at one site.
public struct VaultSignInChoices: Equatable, Sendable {
    public let passkeys: [PasskeyIdentityRecord]
    public let passwords: [PasswordIdentityRecord]

    public init(passkeys: [PasskeyIdentityRecord], passwords: [PasswordIdentityRecord]) {
        self.passkeys = passkeys
        self.passwords = passwords
    }

    public var isEmpty: Bool { passkeys.isEmpty && passwords.isEmpty }
}

public extension VaultIdentities {
    /// Display filter only. The vault compares the exact origin or relying party again when one is used. `allowed` empty
    /// is every passkey of the relying party.
    func choices(forServiceURLs serviceURLs: [String], rpID: String? = nil, allowed: [Data] = []) -> VaultSignInChoices {
        let wanted = Set(serviceURLs.compactMap(ServiceOrigin.normalize))
        return VaultSignInChoices(
            passkeys: passkeys.filter { passkey in
                passkey.fillable && passkey.rpID == rpID && (allowed.isEmpty || allowed.contains(passkey.credentialID))
            },
            passwords: passwords.filter { login in login.origins.contains { wanted.contains($0) } })
    }
}
