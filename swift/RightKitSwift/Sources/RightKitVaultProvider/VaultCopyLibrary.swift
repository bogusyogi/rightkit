import Foundation

/// A C ABI over the sealed vault file. `RightKitVaultProviderFFI` implements it over crate `rightkit-vault-provider-ffi`; a
/// host with functions of its own implements it with its own status table. Every method
/// that answers returns the answer JSON, or throws the mapped `ProviderError` with nothing decoded. The sequence around these
/// calls (refusals, verification, open, close, zeroing) is `VaultCopyBackend`'s and `VaultWriter`'s, not the implementer's.
public protocol VaultCopyLibrary: Sendable {
    /// An open vault. It never outlives one request.
    associatedtype Vault

    /// Refuses to run against a library built for another ABI.
    func checkABI() throws
    func open(path: String, key: Data) throws -> Vault
    func close(_ vault: Vault)

    func identities(_ vault: Vault) throws -> Data
    func passwordFill(_ vault: Vault, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data
    /// A selected fill may bypass a full vault handle; the caller verified the user and supplied the key.
    func selectedPasswordFill(path: String, key: Data, recordID: String, serviceURL: String,
                              expectedUser: String?) throws -> Data
    func passkeyAssert(_ vault: Vault, rpID: String, clientDataHash: Data, credentialID: Data,
                       userVerified: Bool) throws -> Data

    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String,
                   password: String) throws -> Data
    /// `{match: {id, title, revision} | null}`: the one login of the target that a save for `username` may replace.
    func loginUpdateCandidate(path: String, key: Data, targetJSON: String, username: String) throws -> Data
    /// `{id}`: the password of that login replaced, the old one kept in its history.
    func updateLogin(path: String, key: Data, targetJSON: String, recordID: String, revision: UInt64,
                     username: String, password: String) throws -> Data
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String,
                       userVerified: Bool) throws -> Data
}

/// A `VaultCopyLibrary` that supports bounded origin-scoped candidate lookups over the encrypted chooser index
/// (`rkvp_password_candidates_at`) without opening a full vault handle.
public protocol IndexedChooserLibrary: VaultCopyLibrary {
    func indexedPasswordCandidates(vaultPath: String, indexPath: String, vaultKey: Data,
                                   indexKey: Data, serviceURL: String) throws -> Data
}

/// A `VaultCopyLibrary` that can unwrap the 32-byte Account Root Key from the master password (`rkvp_vault_enrol`).
/// The key derivation takes the memory the vault's header asks: an AutoFill extension calls this only up to 64 MiB.
public protocol VaultCopyEnrolLibrary: VaultCopyLibrary {
    func enrol(path: String, password: String) throws -> Data
}

/// What the phone's own vault needs beyond fills: one-time codes, website signals, and the calls that install and sync
/// it (crate `rightkit-vault-provider`, modules `phone` and `signals`). Request JSON field names follow the Rust side.
public protocol PhoneVaultLibrary: VaultCopyLibrary {
    func oneTimeCode(_ vault: Vault, recordID: String, serviceURL: String) throws -> Data
    /// `{entries: [...]}` for `requestJSON` `{services, codes_only}`.
    func loginEntries(_ vault: Vault, requestJSON: String) throws -> Data
    /// One step of getting in; `{screen, ...}`. Blocks: never on the main thread.
    func phoneAccount(requestJSON: Data) throws -> Data
    func joinBegin(requestJSON: Data) throws -> (handle: OpaquePointer?, reply: Data)
    func joinStep(_ join: OpaquePointer, code: String?) throws -> Data
    func joinClose(_ join: OpaquePointer)
    /// `{credential_id, attestation_object}` for the system's own registration request.
    func registerPasskey(path: String, key: Data, requestJSON: String, userVerified: Bool) throws -> Data
    func queueSignal(vaultPath: String, signalJSON: String) throws
    func applySignals(vaultPath: String, key: Data) throws -> Data
    func unlockHeader(requestJSON: Data) throws -> Data
    func installPhoneVault(requestJSON: Data, key: Data) throws
    /// Blocks for the requests: never call it on the main thread.
    func syncPhoneVault(requestJSON: Data, key: Data) throws -> Data
    /// Downloads for the next `syncPhoneVault` of the same account: `{state_path, account, origin, sign_seed_b64}`. It needs
    /// neither the root key nor the device's other seed, changes nothing, and blocks too.
    func preparePhoneSync(requestJSON: Data) throws
    /// Forgets what `preparePhoneSync` holds, the device's keys among it, and ends the waits of `phoneChange`.
    func dropPreparedPhoneSync()
    /// Signs in for one wait, with the request of `preparePhoneSync`, and gives the wait, which must be run once and needs the request no more. It takes up to
    /// half a minute, until another device changes something: `{mark}`, to ask with next, or `{unserved}`.
    func phoneChange(requestJSON: Data, mark: String?) throws -> () throws -> Data
}

public extension PhoneVaultLibrary {
    func preparePhoneSync(requestJSON: Data) throws {}
    func dropPreparedPhoneSync() {}
    func phoneChange(requestJSON: Data, mark: String?) throws -> () throws -> Data {
        { Data(#"{"unserved":true}"#.utf8) }
    }
}

public extension VaultCopyLibrary {
    /// A library without these calls only ever saves a new login.
    func loginUpdateCandidate(path: String, key: Data, targetJSON: String, username: String) throws -> Data {
        throw ProviderError.unavailable
    }
    func updateLogin(path: String, key: Data, targetJSON: String, recordID: String, revision: UInt64,
                     username: String, password: String) throws -> Data {
        throw ProviderError.unavailable
    }

    /// Preserve custom hosts' existing behavior. The bundled RightKit FFI overrides this with the
    /// native one-shot selected reader and retains no full vault session.
    func selectedPasswordFill(path: String, key: Data, recordID: String, serviceURL: String,
                              expectedUser: String?) throws -> Data {
        let vault = try open(path: path, key: key)
        defer { close(vault) }
        return try passwordFill(vault, recordID: recordID, serviceURL: serviceURL, expectedUser: expectedUser)
    }
}

public enum VaultCopyAnswer {
    /// Runs one ABI call, decodes its answer and zeroes the bytes. An answer that does not decode is refused.
    public static func decode<T: Decodable>(_ type: T.Type, _ answer: () throws -> Data) throws -> T {
        var json = try answer()
        defer { json.resetBytes(in: 0..<json.count) }
        guard let value = try? JSONDecoder().decode(T.self, from: json) else { throw refused }
        return value
    }

    /// A C string cannot carry a NUL: a field that holds one would be cut short, so it is refused instead.
    static func refuseNUL(_ fields: String...) throws {
        guard !fields.contains(where: { $0.utf8.contains(0) }) else {
            throw ProviderError.failed("a field holds a NUL byte")
        }
    }

    static var refused: ProviderError { .refused("the vault's answer is not understood") }
}
