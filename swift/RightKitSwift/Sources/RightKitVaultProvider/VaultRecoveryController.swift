#if canImport(Observation) && !os(watchOS)
import Foundation
import Observation

public enum VaultRecoveryPhase: Equatable, Sendable {
    case idle
    case authenticating
    case awaitingRootKey(account: String, generation: UInt64)
    case enrolling
    case completed(deviceID: String, generation: UInt64, newRecoveryCode: String)
    case failed(String)
}

public struct VaultRecoveryBundleInfo: Sendable {
    public let account: String
    public let generation: UInt64
    public let metaJSON: Data

    public init(account: String, generation: UInt64, metaJSON: Data) {
        self.account = account
        self.generation = generation
        self.metaJSON = metaJSON
    }
}

public struct VaultRecoveryCompletion: Equatable, Sendable {
    public let account: String
    public let deviceID: String
    public let rootDevice: String
    public let generation: UInt64
    public let newRecoveryCode: String
    public let syncSnapshotJSON: String

    public init(
        account: String,
        deviceID: String,
        rootDevice: String,
        generation: UInt64,
        newRecoveryCode: String,
        syncSnapshotJSON: String
    ) {
        self.account = account
        self.deviceID = deviceID
        self.rootDevice = rootDevice
        self.generation = generation
        self.newRecoveryCode = newRecoveryCode
        self.syncSnapshotJSON = syncSnapshotJSON
    }
}

/// Thin native access-recovery controller over `VaultSyncFFIBridge` (`rightkit-vault-sync`).
/// Performs only `/v2/recovery/*` HTTPS transport and UI state management; RPR1 canonicalization,
/// HKDF lookup/verifier derivation, Ed25519 proof signing, signed roster verification, recovery
/// device derivation, and signed `RosterEntry` construction execute in Rust.
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultRecoveryController {
    public private(set) var phase: VaultRecoveryPhase = .idle
    public private(set) var lastError: String?

    @ObservationIgnored private let bridge: any VaultSyncFFIBridge
    @ObservationIgnored private let transport: any VaultHTTPTransport
    @ObservationIgnored private let deviceKeys: any VaultDeviceKeyPersistence
    @ObservationIgnored private var handle: VaultRecoveryHandle?
    @ObservationIgnored private var serverOrigin: String?
    @ObservationIgnored private var account: String?
    @ObservationIgnored private var recoveryToken: String?
    @ObservationIgnored private var rawBundleJSON: Data?

    public init(
        bridge: any VaultSyncFFIBridge,
        transport: any VaultHTTPTransport = URLSessionVaultHTTPTransport(),
        deviceKeys: any VaultDeviceKeyPersistence
    ) {
        self.bridge = bridge
        self.transport = transport
        self.deviceKeys = deviceKeys
    }

    deinit {
        if let active = handle {
            bridge.recoveryClose(active)
        }
    }

    /// Cancels any active recovery session and closes/zeroizes its Rust FFI handle.
    public func cancel() {
        closeHandle()
        serverOrigin = nil
        account = nil
        recoveryToken = nil
        rawBundleJSON = nil
        lastError = nil
        phase = .idle
    }

    /// Runs `/v2/recovery/challenge` -> Rust `rkvp_recovery_sign_proof` -> `/v2/recovery/session`
    /// -> `/v2/recovery/bundle`, returning the bundle metadata needed to unwrap the vault root key.
    public func beginAndFetchBundle(
        account: String,
        recoveryCode: String,
        serverOrigin: String
    ) async throws -> VaultRecoveryBundleInfo {
        try bridge.checkABI()
        let validatedOrigin = try VaultOriginPolicy.validatedOrigin(serverOrigin)
        closeHandle()
        lastError = nil
        phase = .authenticating

        var beginReqData = try JSONSerialization.data(withJSONObject: [
            "account": account,
            "recovery_code": recoveryCode,
        ])
        defer { VaultSensitiveBytes.zeroize(&beginReqData) }
        let beginResult = try bridge.recoveryBegin(requestJSON: beginReqData)
        let newHandle = beginResult.handle
        var beginReplyData = beginResult.responseJSON
        defer { VaultSensitiveBytes.zeroize(&beginReplyData) }

        let beginDecoded: RecoveryBeginReply
        do {
            beginDecoded = try JSONDecoder().decode(RecoveryBeginReply.self, from: beginReplyData)
        } catch {
            bridge.recoveryClose(newHandle)
            throw ProviderError.refused("malformed recovery begin response")
        }
        handle = newHandle
        self.serverOrigin = validatedOrigin
        self.account = account

        do {
            // 1. Request single-use challenge.
            let challengeReqBody = try JSONEncoder().encode(beginDecoded.challengeRequest)
            let challengeResp = try await transport.send(
                VaultHTTPRequest(method: "POST", path: "/v2/recovery/challenge", body: challengeReqBody),
                origin: validatedOrigin
            )
            guard (200..<300).contains(challengeResp.statusCode) else {
                throw ProviderError.unavailable
            }
            let challengePayload = try JSONDecoder().decode(RecoveryChallengeReply.self, from: challengeResp.body)

            // 2. Sign proof in Rust, pinning `audience` strictly to the caller's validated HTTPS origin.
            let signInput = try JSONSerialization.data(withJSONObject: [
                "challenge": challengePayload.challenge,
                "audience": validatedOrigin,
                "expiresAt": challengePayload.expiresAt,
            ])
            var proofReplyData = try bridge.recoverySignProof(newHandle, challengeJSON: signInput)
            defer { VaultSensitiveBytes.zeroize(&proofReplyData) }
            let proofDecoded = try JSONDecoder().decode(RecoverySignProofReply.self, from: proofReplyData)

            // 3. Exchange signed proof for recovery bearer token.
            let sessionReqBody = try JSONEncoder().encode(proofDecoded.sessionRequest)
            let sessionResp = try await transport.send(
                VaultHTTPRequest(method: "POST", path: "/v2/recovery/session", body: sessionReqBody),
                origin: validatedOrigin
            )
            guard (200..<300).contains(sessionResp.statusCode) else {
                throw ProviderError.refused("recovery authentication failed")
            }
            let sessionDecoded = try JSONDecoder().decode(RecoverySessionReply.self, from: sessionResp.body)
            recoveryToken = sessionDecoded.token

            // 4. Fetch recovery bundle (meta, roster, generation, statements).
            let bundleResp = try await transport.send(
                VaultHTTPRequest(
                    method: "GET",
                    path: "/v2/recovery/bundle",
                    authorization: "Bearer \(sessionDecoded.token)"
                ),
                origin: validatedOrigin
            )
            guard (200..<300).contains(bundleResp.statusCode) else {
                throw ProviderError.unavailable
            }
            let bundlePreview = try JSONDecoder().decode(RecoveryBundlePreview.self, from: bundleResp.body)
            rawBundleJSON = bundleResp.body
            let metaData = try JSONEncoder().encode(bundlePreview.meta)
            phase = .awaitingRootKey(account: account, generation: bundlePreview.generation)
            return VaultRecoveryBundleInfo(account: account, generation: bundlePreview.generation, metaJSON: metaData)
        } catch {
            closeHandle()
            phase = .failed("Recovery authentication failed.")
            lastError = "Recovery authentication failed."
            throw error
        }
    }

    /// Completes recovery enrollment using the 32-byte Account Root Key unwrapped by password + Secret Key.
    /// Persists the new device's private signing/encryption seeds and verified initial sync snapshot
    /// BEFORE posting `/v2/recovery/enroll` (rolling back persisted keys if the server rejects it),
    /// so the device can sign immediately once enrollment succeeds.
    public func completeEnrollment(
        rootKey: Data,
        rootDevice: String,
        kitGeneration: UInt64
    ) async throws -> VaultRecoveryCompletion {
        guard let active = handle,
              let origin = serverOrigin,
              let account,
              let token = recoveryToken,
              let rawBundleJSON
        else {
            throw ProviderError.refused("recovery session is not ready for enrollment")
        }
        guard rootKey.count == 32 else {
            throw ProviderError.failed("root key must be 32 bytes")
        }

        phase = .enrolling
        lastError = nil

        var ownedRootKey = VaultSensitiveBytes.copyOwned(rootKey)
        defer { VaultSensitiveBytes.zeroize(&ownedRootKey) }

        guard let bundleObject = try JSONSerialization.jsonObject(with: rawBundleJSON) as? [String: Any] else {
            throw ProviderError.refused("malformed recovery bundle")
        }
        let prepareInput = try JSONSerialization.data(withJSONObject: [
            "bundle": bundleObject,
            "root_device": rootDevice,
            "kit_generation": kitGeneration,
        ])

        var prepareData = try bridge.recoveryPrepareEnroll(active, rootKey: ownedRootKey, bundleJSON: prepareInput)
        defer { VaultSensitiveBytes.zeroize(&prepareData) }

        let decoded = try JSONDecoder().decode(RecoveryPrepareEnrollReply.self, from: prepareData)
        guard var rawSignSeed = Data(base64Encoded: decoded.deviceSignSeedB64), rawSignSeed.count == 32,
              var rawEncSeed = Data(base64Encoded: decoded.deviceEncSeedB64), rawEncSeed.count == 32
        else {
            throw ProviderError.refused("invalid device seeds returned by recovery FFI")
        }
        defer {
            VaultSensitiveBytes.zeroize(&rawSignSeed)
            VaultSensitiveBytes.zeroize(&rawEncSeed)
        }

        // Persist the new device's private keys and verified sync snapshot BEFORE posting /v2/recovery/enroll.
        try deviceKeys.saveDeviceState(VaultPersistedDeviceState(
            account: decoded.account,
            deviceID: decoded.deviceID,
            rootDevice: decoded.rootDevice,
            signSeed: VaultSensitiveBytes.copyOwned(rawSignSeed),
            encSeed: VaultSensitiveBytes.copyOwned(rawEncSeed),
            syncSnapshotJSON: decoded.syncSnapshotJSON
        ))

        let enrollBody = try JSONEncoder().encode(decoded.enrollRequest)
        do {
            let enrollResp = try await transport.send(
                VaultHTTPRequest(
                    method: "POST",
                    path: "/v2/recovery/enroll",
                    authorization: "Bearer \(token)",
                    body: enrollBody
                ),
                origin: origin
            )
            guard (200..<300).contains(enrollResp.statusCode) else {
                try? deviceKeys.clearDeviceState(account: account)
                phase = .failed("Server rejected recovery enrollment.")
                lastError = "Server rejected recovery enrollment."
                throw ProviderError.refused("recovery enrollment rejected by server")
            }
        } catch {
            try? deviceKeys.clearDeviceState(account: account)
            throw error
        }

        closeHandle()
        recoveryToken = nil
        self.rawBundleJSON = nil
        phase = .completed(
            deviceID: decoded.deviceID,
            generation: decoded.generation,
            newRecoveryCode: decoded.newRecoveryCode
        )
        return VaultRecoveryCompletion(
            account: decoded.account,
            deviceID: decoded.deviceID,
            rootDevice: decoded.rootDevice,
            generation: decoded.generation,
            newRecoveryCode: decoded.newRecoveryCode,
            syncSnapshotJSON: decoded.syncSnapshotJSON
        )
    }

    private func closeHandle() {
        if let active = handle {
            bridge.recoveryClose(active)
            handle = nil
        }
    }
}

// MARK: - FFI & Wire DTOs

private struct RecoveryBeginReply: Decodable {
    let account: String
    let deviceID: String
    let lookup: String
    let verifier: String
    let challengeRequest: AnyCodableValue

    enum CodingKeys: String, CodingKey {
        case account, lookup, verifier
        case deviceID = "device_id"
        case challengeRequest = "challenge_request"
    }
}

private struct RecoveryChallengeReply: Decodable {
    let challenge: String
    let expiresAt: UInt64
}

private struct RecoverySignProofReply: Decodable {
    let signature: String
    let sessionRequest: AnyCodableValue

    enum CodingKeys: String, CodingKey {
        case signature
        case sessionRequest = "session_request"
    }
}

private struct RecoverySessionReply: Decodable {
    let token: String
}

private struct RecoveryBundlePreview: Decodable {
    let meta: AnyCodableValue
    let generation: UInt64
}

private struct RecoveryPrepareEnrollReply: Decodable {
    let account: String
    let deviceID: String
    let rootDevice: String
    let generation: UInt64
    let enrollRequest: AnyCodableValue
    let newRecoveryCode: String
    let deviceSignSeedB64: String
    let deviceEncSeedB64: String
    let syncSnapshotJSON: String

    enum CodingKeys: String, CodingKey {
        case account, generation
        case deviceID = "device_id"
        case rootDevice = "root_device"
        case enrollRequest = "enroll_request"
        case newRecoveryCode = "new_recovery_code"
        case deviceSignSeedB64 = "device_sign_seed_b64"
        case deviceEncSeedB64 = "device_enc_seed_b64"
        case syncSnapshotJSON = "sync_snapshot_json"
    }
}
#endif
