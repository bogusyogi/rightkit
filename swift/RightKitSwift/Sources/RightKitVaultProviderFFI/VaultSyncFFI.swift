import CRightKitVaultProviderFFI
import Foundation
import RightKitVaultProvider

// Swift C-ABI binding for the sans-IO pairing, recovery, and sync entry points in
// `rightkit-vault-provider-ffi` (backed by `rightkit-vault-sync`).

public struct VaultSyncFFI: VaultSyncFFIBridge {
    public init() {}

    public func checkABI() throws {
        guard rkvp_abi_version() == Int32(RKVP_ABI_VERSION) else {
            throw ProviderError.failed("vault library version")
        }
    }

    // MARK: - Helpers

    private func answer(_ call: (inout RkvpBuffer) -> Int32) throws -> Data {
        var out = RkvpBuffer(data: nil, len: 0)
        let status = call(&out)
        defer { rkvp_buffer_free(&out) }
        guard status == 0 else { throw VaultCopyStatus.providerError(status) }
        guard let bytes = out.data, out.len > 0 else { return Data() }
        return Data(bytes: bytes, count: out.len)
    }

    private func utf8String(_ data: Data) throws -> String {
        guard let text = String(data: data, encoding: .utf8), !text.utf8.contains(0) else {
            throw ProviderError.failed("invalid utf-8 FFI payload")
        }
        return text
    }

    private func requireNoNUL(_ text: String) throws {
        guard !text.utf8.contains(0) else {
            throw ProviderError.failed("invalid FFI string argument")
        }
    }

    private func pointer(for rawValue: UInt) throws -> OpaquePointer {
        guard let ptr = OpaquePointer(bitPattern: rawValue) else {
            throw ProviderError.failed("invalid FFI session handle")
        }
        return ptr
    }

    // MARK: - Pairing (New Device Join)

    public func pairJoinBegin(requestJSON: Data) throws -> (handle: VaultPairingHandle, responseJSON: Data) {
        try checkABI()
        let text = try utf8String(requestJSON)
        var handle: OpaquePointer?
        let response = try answer { out in
            text.withCString { rkvp_pair_join_begin($0, &handle, &out) }
        }
        guard let handle else { throw ProviderError.failed("missing pairing handle") }
        return (VaultPairingHandle(rawValue: UInt(bitPattern: handle)), response)
    }

    public func pairJoinClose(_ handle: VaultPairingHandle) {
        guard let ptr = OpaquePointer(bitPattern: handle.rawValue) else { return }
        rkvp_pair_join_close(ptr)
    }

    public func pairJoinReceiveOffer(_ handle: VaultPairingHandle, offerJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(offerJSON)
        return try answer { out in
            text.withCString { rkvp_pair_join_receive_offer(ptr, $0, &out) }
        }
    }

    public func pairJoinConfirmCode(_ handle: VaultPairingHandle, code: String) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        try requireNoNUL(code)
        return try answer { out in
            code.withCString { rkvp_pair_join_confirm_code(ptr, $0, &out) }
        }
    }

    public func pairJoinCountersign(_ handle: VaultPairingHandle, draftJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(draftJSON)
        return try answer { out in
            text.withCString { rkvp_pair_join_countersign(ptr, $0, &out) }
        }
    }

    public func pairJoinFinish(_ handle: VaultPairingHandle, bundleJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(bundleJSON)
        return try answer { out in
            text.withCString { rkvp_pair_join_finish(ptr, $0, &out) }
        }
    }

    // MARK: - Access Recovery

    public func recoveryBegin(requestJSON: Data) throws -> (handle: VaultRecoveryHandle, responseJSON: Data) {
        try checkABI()
        let text = try utf8String(requestJSON)
        var handle: OpaquePointer?
        let response = try answer { out in
            text.withCString { rkvp_recovery_begin($0, &handle, &out) }
        }
        guard let handle else { throw ProviderError.failed("missing recovery handle") }
        return (VaultRecoveryHandle(rawValue: UInt(bitPattern: handle)), response)
    }

    public func recoveryClose(_ handle: VaultRecoveryHandle) {
        guard let ptr = OpaquePointer(bitPattern: handle.rawValue) else { return }
        rkvp_recovery_close(ptr)
    }

    public func recoverySignProof(_ handle: VaultRecoveryHandle, challengeJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(challengeJSON)
        return try answer { out in
            text.withCString { rkvp_recovery_sign_proof(ptr, $0, &out) }
        }
    }

    public func recoveryPrepareEnroll(_ handle: VaultRecoveryHandle, rootKey: Data, bundleJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(bundleJSON)
        return try answer { out in
            rootKey.withUnsafeBytes { keyRaw in
                let keyPtr = keyRaw.bindMemory(to: UInt8.self).baseAddress
                return text.withCString { bundlePtr in
                    rkvp_recovery_prepare_enroll(ptr, keyPtr, keyRaw.count, bundlePtr, &out)
                }
            }
        }
    }

    // MARK: - Sync & Verified Revocation

    public func syncSessionOpen(
        account: String,
        rootDevice: String?,
        signSeed: Data,
        encSeed: Data,
        snapshotJSON: String?
    ) throws -> VaultSyncHandle {
        try checkABI()
        try requireNoNUL(account)
        if let rootDevice { try requireNoNUL(rootDevice) }
        if let snapshotJSON { try requireNoNUL(snapshotJSON) }

        var handle: OpaquePointer?
        let status: Int32 = account.withCString { acctPtr in
            signSeed.withUnsafeBytes { signRaw in
                encSeed.withUnsafeBytes { encRaw in
                    let signPtr = signRaw.bindMemory(to: UInt8.self).baseAddress
                    let encPtr = encRaw.bindMemory(to: UInt8.self).baseAddress
                    return withOptionalCString(rootDevice) { rootPtr in
                        withOptionalCString(snapshotJSON) { snapPtr in
                            rkvp_sync_session_open(
                                acctPtr,
                                rootPtr,
                                signPtr,
                                signRaw.count,
                                encPtr,
                                encRaw.count,
                                snapPtr,
                                &handle
                            )
                        }
                    }
                }
            }
        }
        guard status == 0, let handle else { throw VaultCopyStatus.providerError(status) }
        return VaultSyncHandle(rawValue: UInt(bitPattern: handle))
    }

    public func syncSessionClose(_ handle: VaultSyncHandle) {
        guard let ptr = OpaquePointer(bitPattern: handle.rawValue) else { return }
        rkvp_sync_session_close(ptr)
    }

    public func syncSessionSnapshot(_ handle: VaultSyncHandle) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        return try answer { out in rkvp_sync_session_snapshot(ptr, &out) }
    }

    public func syncSignSessionChallenge(_ handle: VaultSyncHandle, challengeJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(challengeJSON)
        return try answer { out in
            text.withCString { rkvp_sync_sign_session_challenge(ptr, $0, &out) }
        }
    }

    public func syncPullRequest(_ handle: VaultSyncHandle, limit: Int) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let bounded = max(0, limit)
        return try answer { out in rkvp_sync_pull_request(ptr, bounded, &out) }
    }

    public func syncStagePull(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(responseJSON)
        return try answer { out in
            text.withCString { rkvp_sync_stage_pull(ptr, $0, &out) }
        }
    }

    public func syncConfirmApply(_ handle: VaultSyncHandle, appliedOK: Bool) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        return try answer { out in rkvp_sync_confirm_apply(ptr, appliedOK ? 1 : 0, &out) }
    }

    public func syncPreparePush(_ handle: VaultSyncHandle, requestJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(requestJSON)
        return try answer { out in
            text.withCString { rkvp_sync_prepare_push(ptr, $0, &out) }
        }
    }

    public func syncApplyPushResponse(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data {
        let ptr = try pointer(for: handle.rawValue)
        let text = try utf8String(responseJSON)
        return try answer { out in
            text.withCString { rkvp_sync_apply_push_response(ptr, $0, &out) }
        }
    }

    private func withOptionalCString<R>(_ value: String?, _ body: (UnsafePointer<CChar>?) -> R) -> R {
        guard let value else { return body(nil) }
        return value.withCString { body($0) }
    }
}
