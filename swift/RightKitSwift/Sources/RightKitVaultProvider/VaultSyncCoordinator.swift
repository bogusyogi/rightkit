#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

public struct VaultVerifiedSyncOp: Equatable, Sendable {
    public let serverSeq: UInt64
    public let opID: String
    public let account: String
    public let device: String
    public let counter: UInt64
    public let collection: String
    public let item: String
    public let revision: String
    public let parents: [String]
    public let kind: String
    public let keyEpoch: UInt64
    public let rosterSeq: UInt64
    public let ciphertextHash: String
    public let ciphertext: Data

    public init(
        serverSeq: UInt64,
        opID: String,
        account: String,
        device: String,
        counter: UInt64,
        collection: String,
        item: String,
        revision: String,
        parents: [String],
        kind: String,
        keyEpoch: UInt64,
        rosterSeq: UInt64,
        ciphertextHash: String,
        ciphertext: Data
    ) {
        self.serverSeq = serverSeq
        self.opID = opID
        self.account = account
        self.device = device
        self.counter = counter
        self.collection = collection
        self.item = item
        self.revision = revision
        self.parents = parents
        self.kind = kind
        self.keyEpoch = keyEpoch
        self.rosterSeq = rosterSeq
        self.ciphertextHash = ciphertextHash
        self.ciphertext = ciphertext
    }
}

public struct VaultPendingSyncWrite: Sendable {
    public let collection: String
    public let item: String
    public let kind: String
    public let ciphertext: Data?
    public let resolve: Bool

    public init(collection: String, item: String, kind: String, ciphertext: Data? = nil, resolve: Bool = false) {
        self.collection = collection
        self.item = item
        self.kind = kind
        self.ciphertext = ciphertext
        self.resolve = resolve
    }
}

public struct VaultCollectionKeyMaterial: Sendable {
    public let collection: String
    public let epoch: UInt64
    public let key: Data

    public init(collection: String, epoch: UInt64, key: Data) {
        self.collection = collection
        self.epoch = epoch
        self.key = key
    }
}

public enum VaultSyncPassOutcome: Equatable, Sendable {
    case synced(appliedOps: Int, pushedOps: Int, appliedSeq: UInt64, checkpointPosted: Bool)
    case unverifiedRefusal(status: String)
    case revoked(by: String, rosterSeq: UInt64)
}

public enum VaultSyncStatePhase: Equatable, Sendable {
    case idle
    case syncing
    case synced(appliedSeq: UInt64)
    case warning(String)
    case revoked(by: String, rosterSeq: UInt64)
}

/// Thin native sync coordinator over `VaultSyncFFIBridge` (`rightkit-vault-sync`).
/// Executes only HTTPS transport (`URLSession`) and `VaultSessionLockController` coordination:
/// * All device-session signing, roster chain verification, v2_log op signing/verification,
///   and signed checkpoint creation run inside Rust `rightkit-vault-sync`.
/// * Never advances the committed cursor or posts a checkpoint unless `applyRemoteOps` succeeded.
/// * Never wipes local keys or vault on an unverified HTTP 403/410 or unsigned roster row;
///   invokes `VaultSessionLockController.signOut(revoked: true)` ONLY when Rust reports
///   `status == "revoked" && verifiedRevoked == true`.
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultSyncCoordinator {
    public private(set) var phase: VaultSyncStatePhase = .idle
    public private(set) var lastError: String?

    @ObservationIgnored private let bridge: any VaultSyncFFIBridge
    @ObservationIgnored private let transport: any VaultHTTPTransport
    @ObservationIgnored private let deviceKeys: any VaultDeviceKeyPersistence
    @ObservationIgnored private let sessionLock: VaultSessionLockController?
    @ObservationIgnored private let serverOrigin: String
    @ObservationIgnored private let pageLimit: Int
    @ObservationIgnored private var isSyncInFlight = false
    @ObservationIgnored private var pendingWaiters: [CheckedContinuation<Void, Never>] = []

    public init(
        bridge: any VaultSyncFFIBridge,
        transport: any VaultHTTPTransport = URLSessionVaultHTTPTransport(),
        deviceKeys: any VaultDeviceKeyPersistence,
        sessionLock: VaultSessionLockController? = nil,
        serverOrigin: String,
        pageLimit: Int = 100
    ) {
        self.bridge = bridge
        self.transport = transport
        self.deviceKeys = deviceKeys
        self.sessionLock = sessionLock
        self.serverOrigin = serverOrigin
        self.pageLimit = pageLimit
    }

    /// Runs one end-to-end pull + apply + confirm + checkpoint (+ optional push) sync pass.
    /// Serialized via a single-flight queue on `@MainActor` so concurrent passes never open from
    /// the same persisted snapshot or drop each other's queued outbox entries.
    /// If a queued waiter is cancelled before receiving the gate, it throws `CancellationError`
    /// immediately upon handover (releasing the gate to the next waiter) without loading snapshots,
    /// calling `syncPreparePush`, or persisting state.
    @discardableResult
    public func syncPass(
        account: String,
        localWrites: [VaultPendingSyncWrite] = [],
        collectionKeys: [VaultCollectionKeyMaterial] = [],
        applyRemoteOps: @MainActor ([VaultVerifiedSyncOp]) async throws -> Void
    ) async throws -> VaultSyncPassOutcome {
        try Task.checkCancellation()
        await acquireSingleFlight()
        defer { releaseSingleFlight() }
        try Task.checkCancellation()

        try bridge.checkABI()
        let validatedOrigin = try VaultOriginPolicy.validatedOrigin(serverOrigin)

        guard let persisted = try deviceKeys.loadDeviceState(account: account) else {
            throw ProviderError.needsApp(.notEnrolled)
        }
        var signSeed = VaultSensitiveBytes.copyOwned(persisted.signSeed)
        var encSeed = VaultSensitiveBytes.copyOwned(persisted.encSeed)
        defer {
            VaultSensitiveBytes.zeroize(&signSeed)
            VaultSensitiveBytes.zeroize(&encSeed)
        }

        phase = .syncing
        lastError = nil

        let handle = try bridge.syncSessionOpen(
            account: account,
            rootDevice: persisted.rootDevice,
            signSeed: signSeed,
            encSeed: encSeed,
            snapshotJSON: persisted.syncSnapshotJSON
        )
        defer { bridge.syncSessionClose(handle) }

        // 1. Obtain short-lived device bearer token via Rust-signed /v2/device/session.
        let initialPullReq = try decodePullRequest(try bridge.syncPullRequest(handle, limit: pageLimit))
        let bearerToken: String
        do {
            bearerToken = try await authenticateDevice(
                handle: handle,
                challengeRequest: initialPullReq.challengeRequest,
                origin: validatedOrigin
            )
        } catch {
            // Device auth refusal (e.g. HTTP 401/403) NEVER wipes keys on its own; re-check signed roster if possible.
            phase = .warning("Device authentication failed.")
            lastError = "Device authentication failed."
            throw error
        }

        // 2. Pull -> Stage -> Apply locally -> Confirm -> Checkpoint.
        var totalAppliedOps = 0
        var latestAppliedSeq = initialPullReq.logAfter
        var checkpointPosted = false

        let pullResult = try await runPullPhase(
            handle: handle,
            account: account,
            bearerToken: bearerToken,
            origin: validatedOrigin,
            applyRemoteOps: applyRemoteOps
        )
        switch pullResult {
        case .revoked(let by, let rosterSeq):
            try await handleVerifiedRevocation(account: account, by: by, rosterSeq: rosterSeq)
            return .revoked(by: by, rosterSeq: rosterSeq)
        case .unverifiedRefusal(let status):
            phase = .warning("Server refused sync without signed revocation proof (\(status)).")
            lastError = "Server refused sync without signed revocation proof."
            return .unverifiedRefusal(status: status)
        case .ok(let appliedCount, let appliedSeq, let posted):
            totalAppliedOps += appliedCount
            latestAppliedSeq = appliedSeq
            checkpointPosted = posted
        }

        // 3. Optional push phase.
        var totalPushedOps = 0
        if !localWrites.isEmpty {
            let pushOutcome = try await runPushPhase(
                handle: handle,
                account: account,
                bearerToken: bearerToken,
                origin: validatedOrigin,
                localWrites: localWrites,
                collectionKeys: collectionKeys
            )
            switch pushOutcome {
            case .revoked(let by, let rosterSeq):
                try await handleVerifiedRevocation(account: account, by: by, rosterSeq: rosterSeq)
                return .revoked(by: by, rosterSeq: rosterSeq)
            case .unverifiedRefusal(let status):
                phase = .warning("Server refused push without signed revocation proof (\(status)).")
                lastError = "Server refused push without signed revocation proof."
                return .unverifiedRefusal(status: status)
            case .pushed(let count, let needsRepull):
                totalPushedOps += count
                if needsRepull {
                    let repull = try await runPullPhase(
                        handle: handle,
                        account: account,
                        bearerToken: bearerToken,
                        origin: validatedOrigin,
                        applyRemoteOps: applyRemoteOps
                    )
                    switch repull {
                    case .revoked(let by, let rosterSeq):
                        try await handleVerifiedRevocation(account: account, by: by, rosterSeq: rosterSeq)
                        return .revoked(by: by, rosterSeq: rosterSeq)
                    case .unverifiedRefusal(let status):
                        phase = .warning("Server refused repull without signed revocation proof (\(status)).")
                        lastError = "Server refused repull without signed revocation proof."
                        return .unverifiedRefusal(status: status)
                    case .ok(let appliedCount, let appliedSeq, let posted):
                        totalAppliedOps += appliedCount
                        latestAppliedSeq = appliedSeq
                        checkpointPosted = checkpointPosted || posted
                    }
                }
            }
        }

        phase = .synced(appliedSeq: latestAppliedSeq)
        return .synced(
            appliedOps: totalAppliedOps,
            pushedOps: totalPushedOps,
            appliedSeq: latestAppliedSeq,
            checkpointPosted: checkpointPosted
        )
    }

    // MARK: - Private Phases

    private enum PullPhaseResult {
        case ok(appliedOps: Int, appliedSeq: UInt64, checkpointPosted: Bool)
        case unverifiedRefusal(String)
        case revoked(by: String, rosterSeq: UInt64)
    }

    private enum PushPhaseResult {
        case pushed(count: Int, needsRepull: Bool)
        case unverifiedRefusal(String)
        case revoked(by: String, rosterSeq: UInt64)
    }

    private func acquireSingleFlight() async {
        if !isSyncInFlight {
            isSyncInFlight = true
            return
        }
        await withCheckedContinuation { continuation in
            pendingWaiters.append(continuation)
        }
    }

    private func releaseSingleFlight() {
        if !pendingWaiters.isEmpty {
            let next = pendingWaiters.removeFirst()
            next.resume()
        } else {
            isSyncInFlight = false
        }
    }

    private func authenticateDevice(
        handle: VaultSyncHandle,
        challengeRequest: AnyCodableValue,
        origin: String
    ) async throws -> String {
        let challengeBody = try JSONEncoder().encode(challengeRequest)
        let challengeResp = try await transport.send(
            VaultHTTPRequest(method: "POST", path: "/v2/device/challenge", body: challengeBody),
            origin: origin
        )
        guard (200..<300).contains(challengeResp.statusCode) else {
            throw ProviderError.unavailable
        }
        let challenge = try JSONDecoder().decode(DeviceChallengeWire.self, from: challengeResp.body)
        // Pin audience strictly to the caller's validated HTTPS origin, never trusting server-supplied audience.
        let signInput = try JSONSerialization.data(withJSONObject: [
            "challenge": challenge.challenge,
            "audience": origin,
            "expiresAt": challenge.expiresAt,
        ])
        var signedBody = try bridge.syncSignSessionChallenge(handle, challengeJSON: signInput)
        defer { VaultSensitiveBytes.zeroize(&signedBody) }
        let sessionResp = try await transport.send(
            VaultHTTPRequest(method: "POST", path: "/v2/device/session", body: signedBody),
            origin: origin
        )
        guard (200..<300).contains(sessionResp.statusCode) else {
            throw ProviderError.refused("device session refused")
        }
        let tokenReply = try JSONDecoder().decode(DeviceSessionWire.self, from: sessionResp.body)
        return tokenReply.token
    }

    private func runPullPhase(
        handle: VaultSyncHandle,
        account: String,
        bearerToken: String,
        origin: String,
        applyRemoteOps: @MainActor ([VaultVerifiedSyncOp]) async throws -> Void
    ) async throws -> PullPhaseResult {
        var totalApplied = 0
        var latestSeq: UInt64 = 0
        var postedCheckpoint = false
        let maxPages = 64

        for _ in 0..<maxPages {
            let pullReq = try decodePullRequest(try bridge.syncPullRequest(handle, limit: pageLimit))
            latestSeq = pullReq.logAfter

            let rosterEntries = try await fetchRosterEntries(
                path: pullReq.rosterPath,
                bearerToken: bearerToken,
                origin: origin
            )
            let logResp = try await transport.send(
                VaultHTTPRequest(method: "GET", path: pullReq.logPath, authorization: "Bearer \(bearerToken)"),
                origin: origin
            )

            var stagePayload: [String: Any] = [
                "roster_entries": rosterEntries,
                "http_status": logResp.statusCode,
            ]
            if (200..<300).contains(logResp.statusCode) {
                let logObj = try JSONSerialization.jsonObject(with: logResp.body)
                stagePayload["log_page"] = logObj
                let cpResp = try await transport.send(
                    VaultHTTPRequest(method: "GET", path: pullReq.checkpointsPath, authorization: "Bearer \(bearerToken)"),
                    origin: origin
                )
                if (200..<300).contains(cpResp.statusCode),
                   let cpObj = try? JSONSerialization.jsonObject(with: cpResp.body) as? [String: Any],
                   let cpList = cpObj["checkpoints"] {
                    stagePayload["checkpoints"] = cpList
                }
            } else if let errCode = VaultWorkerErrorParser.errorCode(from: logResp.body) {
                stagePayload["error_code"] = errCode
            }

            let stageReqData = try JSONSerialization.data(withJSONObject: stagePayload)
            let stageRespData = try bridge.syncStagePull(handle, responseJSON: stageReqData)
            let staged = try JSONDecoder().decode(StagePullReply.self, from: stageRespData)

            if staged.status == "revoked" && staged.verifiedRevoked {
                return .revoked(
                    by: staged.revokedBy ?? "",
                    rosterSeq: staged.revokedRosterSeq ?? 0
                )
            }
            if staged.status == "server_contradicts_roster" || staged.status == "unverified_refusal" {
                return .unverifiedRefusal(staged.status)
            }
            guard staged.status == "ok" else {
                throw ProviderError.refused("unexpected sync pull status: \(staged.status)")
            }

            let verifiedOps: [VaultVerifiedSyncOp] = try staged.ops.map { op in
                guard let ciphertext = Data(base64Encoded: op.ciphertextB64) else {
                    throw ProviderError.refused("invalid op ciphertext base64")
                }
                return VaultVerifiedSyncOp(
                    serverSeq: op.serverSeq,
                    opID: op.opID,
                    account: op.account,
                    device: op.device,
                    counter: op.counter,
                    collection: op.collection,
                    item: op.item,
                    revision: op.revision,
                    parents: op.parents,
                    kind: op.kind,
                    keyEpoch: op.keyEpoch,
                    rosterSeq: op.rosterSeq,
                    ciphertextHash: op.ciphertextHash,
                    ciphertext: ciphertext
                )
            }

            // Apply remote ops locally BEFORE confirming cursor advance or emitting any signed checkpoint.
            do {
                try await applyRemoteOps(verifiedOps)
            } catch {
                _ = try? bridge.syncConfirmApply(handle, appliedOK: false)
                throw error
            }

            let confirmData = try bridge.syncConfirmApply(handle, appliedOK: true)
            let confirmed = try JSONDecoder().decode(ConfirmApplyReply.self, from: confirmData)
            let snapshotData = try JSONEncoder().encode(confirmed.snapshot)
            if let snapshotString = String(data: snapshotData, encoding: .utf8) {
                try deviceKeys.updateSyncSnapshot(account: account, snapshotJSON: snapshotString)
            }

            totalApplied += verifiedOps.count
            latestSeq = confirmed.appliedSeq

            // Post signed checkpoint ONLY AFTER local apply succeeded and Rust confirmed & signed it.
            if let checkpointReq = confirmed.checkpointRequest, !checkpointReq.isNull {
                let cpBody = try JSONEncoder().encode(checkpointReq)
                let postResp = try await transport.send(
                    VaultHTTPRequest(
                        method: "POST",
                        path: pullReq.checkpointsPath,
                        authorization: "Bearer \(bearerToken)",
                        body: cpBody
                    ),
                    origin: origin
                )
                if (200..<300).contains(postResp.statusCode) {
                    postedCheckpoint = true
                }
            }

            if !staged.more {
                break
            }
        }
        return .ok(appliedOps: totalApplied, appliedSeq: latestSeq, checkpointPosted: postedCheckpoint)
    }

    private func runPushPhase(
        handle: VaultSyncHandle,
        account: String,
        bearerToken: String,
        origin: String,
        localWrites: [VaultPendingSyncWrite],
        collectionKeys: [VaultCollectionKeyMaterial]
    ) async throws -> PushPhaseResult {
        let keyPayload: [[String: Any]] = collectionKeys.map { ck in
            [
                "collection": ck.collection,
                "epoch": ck.epoch,
                "key_b64": ck.key.base64EncodedString(),
            ]
        }
        let writePayload: [[String: Any]] = localWrites.map { write in
            var dict: [String: Any] = [
                "collection": write.collection,
                "item": write.item,
                "kind": write.kind,
                "resolve": write.resolve,
            ]
            if let ct = write.ciphertext {
                dict["ciphertext_b64"] = ct.base64EncodedString()
            }
            return dict
        }
        var prepInput = try JSONSerialization.data(withJSONObject: [
            "collection_keys": keyPayload,
            "writes": writePayload,
        ])
        defer { VaultSensitiveBytes.zeroize(&prepInput) }
        var prepRespData = try bridge.syncPreparePush(handle, requestJSON: prepInput)
        defer { VaultSensitiveBytes.zeroize(&prepRespData) }
        let prepared = try JSONDecoder().decode(PreparePushReply.self, from: prepRespData)
        let snapshotData = try JSONEncoder().encode(prepared.snapshot)
        if let snapshotString = String(data: snapshotData, encoding: .utf8) {
            try deviceKeys.updateSyncSnapshot(account: account, snapshotJSON: snapshotString)
        }

        var totalAccepted = 0
        var needsRepull = false

        for batch in prepared.batches {
            let batchBody = try JSONEncoder().encode(batch)
            let pushResp = try await transport.send(
                VaultHTTPRequest(
                    method: "POST",
                    path: prepared.pushPath,
                    authorization: "Bearer \(bearerToken)",
                    body: batchBody
                ),
                origin: origin
            )

            let pushedOpsObj: Any
            if let batchDict = try JSONSerialization.jsonObject(with: batchBody) as? [String: Any],
               let ops = batchDict["ops"] {
                pushedOpsObj = ops
            } else {
                pushedOpsObj = []
            }

            var applyPayload: [String: Any] = [
                "pushed_ops": pushedOpsObj,
                "http_status": pushResp.statusCode,
            ]
            var checkRoster = !(200..<300).contains(pushResp.statusCode)
            if (200..<300).contains(pushResp.statusCode),
               let respObj = try? JSONSerialization.jsonObject(with: pushResp.body) as? [String: Any],
               let outcomes = respObj["outcomes"] {
                applyPayload["outcomes"] = outcomes
                if let list = outcomes as? [[String: Any]],
                   list.contains(where: { ($0["code"] as? String) == "device_revoked" }) {
                    checkRoster = true
                }
            } else if let errCode = VaultWorkerErrorParser.errorCode(from: pushResp.body) {
                applyPayload["error_code"] = errCode
            }

            if checkRoster {
                let pullReq = try decodePullRequest(try bridge.syncPullRequest(handle, limit: pageLimit))
                let entries = try await fetchRosterEntries(
                    path: pullReq.rosterPath,
                    bearerToken: bearerToken,
                    origin: origin
                )
                applyPayload["roster_entries"] = entries
            }

            let applyInput = try JSONSerialization.data(withJSONObject: applyPayload)
            let applyData = try bridge.syncApplyPushResponse(handle, responseJSON: applyInput)
            let applied = try JSONDecoder().decode(ApplyPushReply.self, from: applyData)

            if applied.status == "revoked" && applied.verifiedRevoked {
                return .revoked(
                    by: applied.revokedBy ?? "",
                    rosterSeq: applied.revokedRosterSeq ?? 0
                )
            }
            if applied.status == "server_contradicts_roster" || applied.status == "unverified_refusal" {
                return .unverifiedRefusal(applied.status)
            }
            totalAccepted += applied.accepted + applied.duplicates
            needsRepull = needsRepull || applied.needsRepull
        }

        return .pushed(count: totalAccepted, needsRepull: needsRepull)
    }

    private func fetchRosterEntries(
        path: String,
        bearerToken: String,
        origin: String
    ) async throws -> [Any] {
        let resp = try await transport.send(
            VaultHTTPRequest(method: "GET", path: path, authorization: "Bearer \(bearerToken)"),
            origin: origin
        )
        guard (200..<300).contains(resp.statusCode) else {
            return []
        }
        guard let obj = try? JSONSerialization.jsonObject(with: resp.body) as? [String: Any],
              let entries = obj["entries"] as? [Any]
        else {
            return []
        }
        return entries
    }

    /// Invoked ONLY after Rust proves revocation from the signed roster anchored to the pinned root.
    /// Serializes local vault & `ProviderSyncHost` wipe through `VaultSessionLockController.signOut(revoked: true)`.
    private func handleVerifiedRevocation(account: String, by: String, rosterSeq: UInt64) async throws {
        phase = .revoked(by: by, rosterSeq: rosterSeq)
        lastError = nil
        try deviceKeys.clearDeviceState(account: account)
        if let sessionLock {
            try await sessionLock.signOut(revoked: true)
        }
    }

    private func decodePullRequest(_ data: Data) throws -> PullRequestReply {
        try JSONDecoder().decode(PullRequestReply.self, from: data)
    }
}

// MARK: - FFI & Wire DTOs

private struct PullRequestReply: Decodable {
    let rosterPath: String
    let logPath: String
    let checkpointsPath: String
    let challengeRequest: AnyCodableValue
    let rosterAfter: UInt64
    let logAfter: UInt64
    let deviceID: String

    enum CodingKeys: String, CodingKey {
        case rosterPath = "roster_path"
        case logPath = "log_path"
        case checkpointsPath = "checkpoints_path"
        case challengeRequest = "challenge_request"
        case rosterAfter = "roster_after"
        case logAfter = "log_after"
        case deviceID = "device_id"
    }
}

private struct DeviceChallengeWire: Decodable {
    let challenge: String
    let expiresAt: UInt64
}

private struct DeviceSessionWire: Decodable {
    let token: String
}

private struct StagePullOpWire: Decodable {
    let serverSeq: UInt64
    let opID: String
    let account: String
    let device: String
    let counter: UInt64
    let collection: String
    let item: String
    let revision: String
    let parents: [String]
    let kind: String
    let keyEpoch: UInt64
    let rosterSeq: UInt64
    let ciphertextHash: String
    let ciphertextB64: String

    enum CodingKeys: String, CodingKey {
        case serverSeq = "server_seq"
        case opID = "op_id"
        case account, device, counter, collection, item, revision, parents, kind
        case keyEpoch = "key_epoch"
        case rosterSeq = "roster_seq"
        case ciphertextHash = "ciphertext_hash"
        case ciphertextB64 = "ciphertext_b64"
    }
}

private struct StagePullReply: Decodable {
    let status: String
    let verifiedRevoked: Bool
    let revokedBy: String?
    let revokedRosterSeq: UInt64?
    let nextCursor: UInt64
    let more: Bool
    let ops: [StagePullOpWire]
    let checkpointReady: Bool

    enum CodingKeys: String, CodingKey {
        case status
        case verifiedRevoked = "verified_revoked"
        case revokedBy = "revoked_by"
        case revokedRosterSeq = "revoked_roster_seq"
        case nextCursor = "next_cursor"
        case more, ops
        case checkpointReady = "checkpoint_ready"
    }
}

private struct ConfirmApplyReply: Decodable {
    let committed: Bool
    let appliedSeq: UInt64
    let rosterSeq: UInt64
    let checkpointRequest: AnyCodableValue?
    let snapshot: AnyCodableValue

    enum CodingKeys: String, CodingKey {
        case committed
        case appliedSeq = "applied_seq"
        case rosterSeq = "roster_seq"
        case checkpointRequest = "checkpoint_request"
        case snapshot
    }
}

private struct PreparePushReply: Decodable {
    let pushPath: String
    let batches: [AnyCodableValue]
    let pendingCount: Int
    let snapshot: AnyCodableValue

    enum CodingKeys: String, CodingKey {
        case pushPath = "push_path"
        case batches
        case pendingCount = "pending_count"
        case snapshot
    }
}

private struct ApplyPushReply: Decodable {
    let status: String
    let verifiedRevoked: Bool
    let revokedBy: String?
    let revokedRosterSeq: UInt64?
    let accepted: Int
    let duplicates: Int
    let conflicts: Int
    let needsRepull: Bool

    enum CodingKeys: String, CodingKey {
        case status
        case verifiedRevoked = "verified_revoked"
        case revokedBy = "revoked_by"
        case revokedRosterSeq = "revoked_roster_seq"
        case accepted, duplicates, conflicts
        case needsRepull = "needs_repull"
    }
}

private extension AnyCodableValue {
    var isNull: Bool {
        if case .null = self { return true }
        return false
    }
}
#endif
