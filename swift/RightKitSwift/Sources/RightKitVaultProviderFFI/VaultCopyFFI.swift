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

    public func loginUpdateCandidate(path: String, key: Data, targetJSON: String, username: String) throws -> Data {
        try answer { out in
            path.withCString { path in
                key.withUnsafeBytes { raw in
                    targetJSON.withCString { target in
                        username.withCString { username in
                            rkvp_login_update_candidate(path, raw.baseAddress?.assumingMemoryBound(to: UInt8.self),
                                                        raw.count, target, username, &out)
                        }
                    }
                }
            }
        }
    }

    public func updateLogin(path: String, key: Data, targetJSON: String, recordID: String, revision: UInt64,
                            username: String, password: String) throws -> Data {
        try answer { out in
            path.withCString { path in
                key.withUnsafeBytes { raw in
                    targetJSON.withCString { target in
                        recordID.withCString { record in
                            username.withCString { username in
                                password.withCString { password in
                                    rkvp_update_login(path, raw.baseAddress?.assumingMemoryBound(to: UInt8.self),
                                                      raw.count, target, record, revision, username, password, &out)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    public func vaultItems(path: String, key: Data, requestJSON: Data) throws -> Data {
        try answer { out in
            path.withCString { path in
                Self.withText(requestJSON) { request in
                    key.withUnsafeBytes { raw in
                        rkvp_vault_items(path, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, request, &out)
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
    /// the master password (`rkvp_vault_enrol`). Never call from an AutoFill extension.
    public func enrol(path: String, password: String) throws -> Data {
        try checkABI()
        guard [path, password].allSatisfy({ !$0.utf8.contains(0) }) else {
            throw ProviderError.failed("invalid enrolment argument")
        }
        return try answer { out in
            path.withCString { path in
                password.withCString { rkvp_vault_enrol(path, $0, &out) }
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


/// The phone's own vault: the calls of `rightkit-vault-provider`'s `phone` and `signals` modules.
extension VaultCopyFFI: PhoneVaultLibrary {
    public func oneTimeCode(_ vault: OpaquePointer, recordID: String, serviceURL: String) throws -> Data {
        try answer { out in
            recordID.withCString { record in
                serviceURL.withCString { rkvp_one_time_code(vault, record, $0, &out) }
            }
        }
    }

    public func loginEntries(_ vault: OpaquePointer, requestJSON: String) throws -> Data {
        try answer { out in requestJSON.withCString { rkvp_login_entries(vault, $0, &out) } }
    }

    public func phoneAccount(requestJSON: Data) throws -> Data {
        try checkABI()
        return try answer { out in Self.withText(requestJSON) { rkvp_phone_account($0, &out) } }
    }

    public func joinBegin(requestJSON: Data) throws -> (handle: OpaquePointer?, reply: Data) {
        try checkABI()
        var handle: OpaquePointer?
        let reply = try answer { out in Self.withText(requestJSON) { rkvp_join_begin($0, &handle, &out) } }
        return (handle, reply)
    }

    public func joinStep(_ join: OpaquePointer, code: String?) throws -> Data {
        try answer { out in
            guard let code else { return rkvp_join_step(join, nil, &out) }
            return code.withCString { rkvp_join_step(join, $0, &out) }
        }
    }

    public func joinClose(_ join: OpaquePointer) {
        rkvp_join_close(join)
    }

    /// The vault core's idle and background rule.
    public static func mustLock(now: Date, lastActivity: Date, backgroundedAt: Date?) -> Bool {
        rkvp_must_lock(UInt64(max(0, now.timeIntervalSince1970)), UInt64(max(0, lastActivity.timeIntervalSince1970)),
                       backgroundedAt.map { Int64($0.timeIntervalSince1970) } ?? -1) == 1
    }

    public func registerPasskey(path: String, key: Data, requestJSON: String, userVerified: Bool) throws -> Data {
        try answer { out in
            path.withCString { path in
                key.withUnsafeBytes { raw in
                    requestJSON.withCString { request in
                        rkvp_passkey_register(path, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, request,
                                              userVerified ? 1 : 0, &out)
                    }
                }
            }
        }
    }

    public func queueSignal(vaultPath: String, signalJSON: String) throws {
        try checkABI()
        let code = vaultPath.withCString { path in
            signalJSON.withCString { rkvp_signal_queue(path, $0) }
        }
        guard code == 0 else { throw ProviderError.failed("the signal was not kept (\(code))") }
    }

    public func applySignals(vaultPath: String, key: Data) throws -> Data {
        try answer { out in
            vaultPath.withCString { path in
                key.withUnsafeBytes { raw in
                    rkvp_signals_apply(path, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, &out)
                }
            }
        }
    }

    public func unlockHeader(requestJSON: Data) throws -> Data {
        try checkABI()
        return try answer { out in
            Self.withText(requestJSON) { rkvp_unlock_header($0, &out) }
        }
    }

    public func installPhoneVault(requestJSON: Data, key: Data) throws {
        try checkABI()
        let code = Self.withText(requestJSON) { request in
            key.withUnsafeBytes { raw in
                rkvp_phone_install(request, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
            }
        }
        guard code == 0 else { throw ProviderError.failed("the vault was not installed (\(code))") }
    }

    public func preparePhoneSync(requestJSON: Data) throws {
        try checkABI()
        let code = Self.withText(requestJSON) { rkvp_phone_prepare($0) }
        guard code == 0 else { throw ProviderError.failed("the sync was not prepared (\(code))") }
    }

    public func dropPreparedPhoneSync() { _ = rkvp_phone_prepare(nil) }

    public func phoneChange(requestJSON: Data, mark: String?) throws -> () throws -> Data {
        try checkABI()
        var live: OpaquePointer?
        let code = Self.withText(requestJSON) { request in
            guard let mark else { return rkvp_phone_live_begin(request, nil, &live) }
            return mark.withCString { rkvp_phone_live_begin(request, $0, &live) }
        }
        guard code == 0, let live else { throw ProviderError.failed("the wait did not start (\(code))") }
        return { try self.answer { out in rkvp_phone_live_wait(live, &out) } }
    }

    public func syncPhoneVault(requestJSON: Data, key: Data) throws -> Data {
        try checkABI()
        return try answer { out in
            Self.withText(requestJSON) { request in
                key.withUnsafeBytes { raw in
                    rkvp_phone_sync(request, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, &out)
                }
            }
        }
    }

    /// `data` as a NUL-terminated C string, in a copy that is zeroed afterwards.
    private static func withText<T>(_ data: Data, _ body: (UnsafePointer<CChar>) -> T) -> T {
        var text = [CChar](repeating: 0, count: data.count + 1)
        text.withUnsafeMutableBytes { _ = data.copyBytes(to: $0) }
        defer { text.withUnsafeMutableBytes { $0.initializeMemory(as: UInt8.self, repeating: 0) } }
        return text.withUnsafeBufferPointer { body($0.baseAddress!) }
    }
}
