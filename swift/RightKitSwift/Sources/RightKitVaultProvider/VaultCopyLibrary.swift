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
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String,
                       userVerified: Bool) throws -> Data
}

/// A `VaultCopyLibrary` that supports bounded origin-scoped candidate lookups over the encrypted chooser index
/// (`rkvp_password_candidates_at`) without opening a full vault handle.
public protocol IndexedChooserLibrary: VaultCopyLibrary {
    func indexedPasswordCandidates(vaultPath: String, indexPath: String, vaultKey: Data,
                                   indexKey: Data, serviceURL: String) throws -> Data
}

/// A `VaultCopyLibrary` that can unwrap the 32-byte Account Root Key once at host-app enrolment (`rkvp_vault_enrol`).
/// Never called from an AutoFill extension.
public protocol VaultCopyEnrolLibrary: VaultCopyLibrary {
    func enrol(path: String, password: String, secretKey: String) throws -> Data
}

public extension VaultCopyLibrary {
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
