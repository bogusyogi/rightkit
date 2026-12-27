import CRightKitVaultProviderFFI
import Foundation
import RightKitVaultProvider

// The Swift side of the C ABI in crate `rightkit-vault-provider-ffi`. The functions are in the host's static library, which
// its targets link; this target only declares them. The sequence around the calls (refusals, verification, open, close,
// zeroing) and the parsing are `VaultCopyBackend`'s and `VaultWriter`'s.

/// The C ABI as the provider reads it. A failed status zeroes the answer and throws its mapped error.
public struct VaultCopyFFI: VaultCopyItemLibrary, IndexedChooserLibrary, VaultCopyEnrolLibrary {
    public init() {}

    /// Refuses to run against a library built for another ABI.
    public func checkABI() throws {
        guard rkvp_abi_version() == Int32(RKVP_ABI_VERSION) else { throw ProviderError.failed("vault library version") }
    }

    public func open(path: String, key: Data) throws -> OpaquePointer {
        var handle: OpaquePointer?
        let status: Int32 = key.withUnsafeBytes { raw in
            let base = raw.bindMemory(to: UInt8.self).baseAddress
            return path.withCString { rkvp_vault_open($0, base, raw.count, &handle) }
        }
        guard status == 0, let handle else { throw VaultCopyStatus.providerError(status) }
        return handle
    }

    public func close(_ vault: OpaquePointer) {
        rkvp_vault_close(vault)
    }

    /// Runs one call that fills a buffer, copies it out and has Rust zero and free it.
    private func answer(_ call: (inout RkvpBuffer) -> Int32) throws -> Data {
        var out = RkvpBuffer(data: nil, len: 0)
        let status = call(&out)
        defer { rkvp_buffer_free(&out) }
        guard status == 0 else { throw VaultCopyStatus.providerError(status) }
        guard let bytes = out.data, out.len > 0 else { return Data() }
        return Data(bytes: bytes, count: out.len)
    }

    public func identities(_ vault: OpaquePointer) throws -> Data {
        try answer { rkvp_vault_identities(vault, &$0) }
    }

    public func passwordFill(_ vault: OpaquePointer, recordID: String, serviceURL: String,
                             expectedUser: String?) throws -> Data {
        try answer { out in
            recordID.withCString { record in
                serviceURL.withCString { service in
                    if let user = expectedUser {
                        return user.withCString { rkvp_password_fill(vault, record, service, $0, &out) }
                    }
                    return rkvp_password_fill(vault, record, service, nil, &out)
                }
            }
        }
    }

    public func selectedPasswordFill(path: String, key: Data, recordID: String, serviceURL: String,
                                     expectedUser: String?) throws -> Data {
        try answer { out in
            key.withUnsafeBytes { raw in
                let base = raw.bindMemory(to: UInt8.self).baseAddress
                return path.withCString { path in
                    recordID.withCString { record in
                        serviceURL.withCString { service in
                            if let user = expectedUser {
                                return user.withCString {
                                    rkvp_password_fill_at(path, base, raw.count, record, service, $0, &out)
                                }
                            }
                            return rkvp_password_fill_at(path, base, raw.count, record, service, nil, &out)
                        }
                    }
                }
            }
        }
    }

    /// Call only with an independently provisioned index key released within the
    /// same native verification session as the vault key. No fallback or prompt here.
    public func indexedPasswordCandidates(vaultPath: String, indexPath: String, vaultKey: Data,
                                          indexKey: Data, serviceURL: String) throws -> Data {
        try checkABI()
        guard [vaultPath, indexPath, serviceURL].allSatisfy({ !$0.utf8.contains(0) }) else {
            throw ProviderError.failed("invalid chooser argument")
        }
        return try answer { out in
            vaultPath.withCString { vault in
                indexPath.withCString { index in
                    serviceURL.withCString { service in
                        vaultKey.withUnsafeBytes { root in
                            indexKey.withUnsafeBytes { chooser in
                                var request = RkvpChooserRequest(
                                    vault_path: vault, index_path: index,
                                    root_key: root.bindMemory(to: UInt8.self).baseAddress, root_key_len: root.count,
                                    index_key: chooser.bindMemory(to: UInt8.self).baseAddress, index_key_len: chooser.count,
                                    service_url: service
                                )
                                return rkvp_password_candidates_at(&request, &out)
                            }
                        }
                    }
                }
            }
        }
    }

    public func passkeyAssert(_ vault: OpaquePointer, rpID: String, clientDataHash: Data, credentialID: Data,
                              userVerified: Bool) throws -> Data {
        try answer { out in
            rpID.withCString { rp in
                clientDataHash.withUnsafeBytes { hash in
                    credentialID.withUnsafeBytes { credential in
                        var asked = RkvpAssertRequest(
                            rp_id: rp,
                            client_data_hash: hash.bindMemory(to: UInt8.self).baseAddress,
                            client_data_hash_len: hash.count,
                            credential_id: credential.bindMemory(to: UInt8.self).baseAddress,
                            credential_id_len: credential.count,
                            user_verified: userVerified ? 1 : 0
                        )
                        return rkvp_passkey_assert(vault, &asked, &out)
                    }
                }
            }
        }
    }

    public func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String,
                          password: String) throws -> Data {
        try answer { out in
            path.withCString { path in
                key.withUnsafeBytes { raw in
                    targetJSON.withCString { target in
                        title.withCString { title in
                            username.withCString { username in
                                password.withCString { password in
                                    rkvp_save_login(path, raw.baseAddress?.assumingMemoryBound(to: UInt8.self), raw.count,
                                                   target, title, username, password, &out)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    public func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String,
                              userVerified: Bool) throws -> Data {
        try answer { out in
            path.withCString { path in
                key.withUnsafeBytes { raw in
                    callerJSON.withCString { caller in
                        creationJSON.withCString { creation in
                            rkvp_passkey_create(path, raw.baseAddress?.assumingMemoryBound(to: UInt8.self), raw.count,
                                               caller, creation, userVerified ? 1 : 0, &out)
                        }
                    }
                }
            }
        }
    }

    /// The core's generator over its options JSON. Nothing is stored.
    public func generatePassword(optionsJSON: String) throws -> Data {
        try answer { out in optionsJSON.withCString { rkvp_generate_password($0, &out) } }
    }

    /// Enrols this device from the host app: unwraps the 32-byte Account Root Key once using
    /// password + printed Secret Key (`rkvp_vault_enrol`). Never call from an AutoFill extension.
    public func enrol(path: String, password: String, secretKey: String) throws -> Data {
        try checkABI()
        guard [path, password, secretKey].allSatisfy({ !$0.utf8.contains(0) }) else {
            throw ProviderError.failed("invalid enrolment argument")
        }
        return try answer { out in
            path.withCString { path in
                password.withCString { password in
                    secretKey.withCString { secretKey in
                        rkvp_vault_enrol(path, password, secretKey, &out)
                    }
                }
            }
        }
    }

    public func fillItems(_ vault: OpaquePointer) throws -> Data {
        try answer { rkvp_vault_fill_items(vault, &$0) }
    }

    public func cardFill(_ vault: OpaquePointer, recordID: String) throws -> Data {
        try answer { out in recordID.withCString { rkvp_card_fill(vault, $0, &out) } }
    }

    public func addressFill(_ vault: OpaquePointer, recordID: String, addressID: String) throws -> Data {
        try answer { out in
            recordID.withCString { record in
                addressID.withCString { address in rkvp_address_fill(vault, record, address, &out) }
            }
        }
    }
}

