#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

/// Origin validation for `rightkit-sync-v2/1` endpoints.
/// Enforces strict HTTPS by default; local loopback HTTP is admitted only when explicitly enabled for dev harnesses.
public enum SyncOriginPolicy {
    public static func validate(_ raw: String, allowLoopbackHTTP: Bool = false) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              let host = components.host?.lowercased(), !host.isEmpty else {
            return nil
        }
        if scheme == "https" {
            guard ServiceOrigin.normalize(trimmed) != nil || host.hasSuffix(".localhost") || host == "localhost" else {
                return nil
            }
        } else if scheme == "http" && allowLoopbackHTTP {
            guard host == "localhost" || host == "127.0.0.1" || host == "::1" || host.hasSuffix(".localhost") else {
                return nil
            }
        } else {
            return nil
        }
        var clean = URLComponents()
        clean.scheme = scheme
        clean.host = host
        clean.port = components.port
        return clean.url
    }
}

/// Metadata reported by `GET /v2/sync/health`.
public struct SyncServerHealth: Decodable, Equatable, Sendable {
    public let ok: Bool
    public let protocolVersion: String
    public let maxPushOps: Int
    public let signatureVerify: Bool

    enum CodingKeys: String, CodingKey {
        case ok
        case protocolVersion = "protocol"
        case maxPushOps = "max_push_ops"
        case signatureVerify = "signature_verify"
    }

    public init(ok: Bool, protocolVersion: String, maxPushOps: Int, signatureVerify: Bool) {
        self.ok = ok
        self.protocolVersion = protocolVersion
        self.maxPushOps = maxPushOps
        self.signatureVerify = signatureVerify
    }
}

/// Active account credentials for `rightkit-sync-v2/1` sync calls.
public struct VaultSyncSessionCredentials: Equatable, Sendable {
    public let origin: URL
    public let accountID: String
    public let deviceID: String
    public let bearerToken: String

    public init(origin: URL, accountID: String, deviceID: String, bearerToken: String) {
        self.origin = origin
        self.accountID = accountID
        self.deviceID = deviceID
        self.bearerToken = bearerToken
    }
}

/// A queued offline operation waiting to be pushed to `/v2/sync/log/push`.
public struct VaultOfflineMutation: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let recordID: String
    public let seq: Int64
    public let prevHash: String
    public let opCiphertextBase64: String
    public let createdAt: Date
    public var retryCount: Int

    public init(id: String = UUID().uuidString, recordID: String, seq: Int64, prevHash: String,
                opCiphertextBase64: String, createdAt: Date = Date(), retryCount: Int = 0) {
        self.id = id
        self.recordID = recordID
        self.seq = seq
        self.prevHash = prevHash
        self.opCiphertextBase64 = opCiphertextBase64
        self.createdAt = createdAt
        self.retryCount = retryCount
    }
}

/// A remote log operation returned by `GET /v2/sync/log`.
public struct VaultRemoteLogEntry: Codable, Equatable, Sendable {
    public let seq: Int64
    public let deviceID: String
    public let recordID: String?
    public let prevHash: String
    public let opCiphertextBase64: String

    public init(seq: Int64, deviceID: String, recordID: String? = nil,
                prevHash: String = "", opCiphertextBase64: String) {
        self.seq = seq
        self.deviceID = deviceID
        self.recordID = recordID
        self.prevHash = prevHash
        self.opCiphertextBase64 = opCiphertextBase64
    }
}

/// Roster entry returned by `GET /v2/sync/roster`.
public struct VaultRosterEntry: Codable, Equatable, Sendable {
    public let seq: Int64
    public let deviceID: String
    public let action: String

    public init(seq: Int64, deviceID: String, action: String) {
        self.seq = seq
        self.deviceID = deviceID
        self.action = action
    }
}

/// Conflict surfaced when a queued local mutation collides with a remote log operation on the same record.
public struct VaultSyncConflict: Identifiable, Equatable, Sendable {
    public let id: String
    public let recordID: String
    public let localMutation: VaultOfflineMutation
    public let remoteEntry: VaultRemoteLogEntry

    public init(id: String = UUID().uuidString, recordID: String,
                localMutation: VaultOfflineMutation, remoteEntry: VaultRemoteLogEntry) {
        self.id = id
        self.recordID = recordID
        self.localMutation = localMutation
        self.remoteEntry = remoteEntry
    }
}

public enum VaultConflictResolution: Equatable, Sendable {
    case keepLocal
    case keepRemote
    case keepBoth
}

public enum VaultSyncStatus: Equatable, Sendable {
    case idle
    case syncing
    case synced(at: Date, cursor: Int64)
    case offline(pendingCount: Int)
    case conflict(count: Int)
    case revoked
    case error(String)
}

public enum VaultSyncTransportError: Error, Equatable, Sendable {
    case invalidOrigin
    case unauthorized
    case revoked
    case httpStatus(Int, String)
    case network(String)
    case invalidResponse
}

/// Injectable `rightkit-sync-v2/1` sync transport so unit tests run offline and deterministic.
public protocol VaultSyncTransport: Sendable {
    func fetchHealth(origin: URL) async throws -> SyncServerHealth
    func pullRoster(credentials: VaultSyncSessionCredentials, after: Int64) async throws -> [VaultRosterEntry]
    func pullLog(credentials: VaultSyncSessionCredentials, after: Int64, limit: Int) async throws -> (entries: [VaultRemoteLogEntry], nextCursor: Int64)
    func pushLog(credentials: VaultSyncSessionCredentials, mutations: [VaultOfflineMutation]) async throws -> Int64
    func putCheckpoint(credentials: VaultSyncSessionCredentials, cursor: Int64) async throws
}

/// Concrete `URLSession` client implementing `rightkit-sync-v2/1` routes.
public struct URLSessionVaultSyncTransport: VaultSyncTransport {
    private let session: URLSession

    public init(session: URLSession = .shared) {
        self.session = session
    }

    public func fetchHealth(origin: URL) async throws -> SyncServerHealth {
        let url = origin.appendingPathComponent("v2/sync/health")
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        let data = try await send(request)
        guard let decoded = try? JSONDecoder().decode(SyncServerHealth.self, from: data) else {
            throw VaultSyncTransportError.invalidResponse
        }
        return decoded
    }

    public func pullRoster(credentials: VaultSyncSessionCredentials, after: Int64) async throws -> [VaultRosterEntry] {
        guard var components = URLComponents(url: credentials.origin.appendingPathComponent("v2/sync/roster"),
                                             resolvingAgainstBaseURL: false) else {
            throw VaultSyncTransportError.invalidOrigin
        }
        components.queryItems = [URLQueryItem(name: "after", value: String(after))]
        guard let url = components.url else { throw VaultSyncTransportError.invalidOrigin }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("Bearer \(credentials.bearerToken)", forHTTPHeaderField: "Authorization")
        let data = try await send(request)
        guard let envelope = try? JSONDecoder().decode(RosterEnvelope.self, from: data) else {
            throw VaultSyncTransportError.invalidResponse
        }
        return envelope.entries
    }

    public func pullLog(credentials: VaultSyncSessionCredentials, after: Int64, limit: Int) async throws -> (entries: [VaultRemoteLogEntry], nextCursor: Int64) {
        guard var components = URLComponents(url: credentials.origin.appendingPathComponent("v2/sync/log"),
                                             resolvingAgainstBaseURL: false) else {
            throw VaultSyncTransportError.invalidOrigin
        }
        components.queryItems = [
            URLQueryItem(name: "after", value: String(after)),
            URLQueryItem(name: "limit", value: String(limit)),
        ]
        guard let url = components.url else { throw VaultSyncTransportError.invalidOrigin }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("Bearer \(credentials.bearerToken)", forHTTPHeaderField: "Authorization")
        let data = try await send(request)
        guard let envelope = try? JSONDecoder().decode(LogPullEnvelope.self, from: data) else {
            throw VaultSyncTransportError.invalidResponse
        }
        let maxSeq = envelope.ops.map(\.seq).max() ?? after
        return (envelope.ops, max(envelope.cursor ?? maxSeq, after))
    }

    public func pushLog(credentials: VaultSyncSessionCredentials, mutations: [VaultOfflineMutation]) async throws -> Int64 {
        let url = credentials.origin.appendingPathComponent("v2/sync/log/push")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("Bearer \(credentials.bearerToken)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        let payload = LogPushRequest(ops: mutations.map {
            LogPushOp(seq: $0.seq, prev: $0.prevHash, op: $0.opCiphertextBase64)
        })
        request.httpBody = try JSONEncoder().encode(payload)
        let data = try await send(request)
        if let ack = try? JSONDecoder().decode(LogPushAck.self, from: data) {
            return ack.cursor ?? (mutations.map(\.seq).max() ?? 0)
        }
        return mutations.map(\.seq).max() ?? 0
    }

    public func putCheckpoint(credentials: VaultSyncSessionCredentials, cursor: Int64) async throws {
        let url = credentials.origin.appendingPathComponent("v2/sync/checkpoints")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("Bearer \(credentials.bearerToken)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(CheckpointRequest(checkpoint: CheckpointBody(device: credentials.deviceID, seq: cursor)))
        _ = try await send(request)
    }

    private func send(_ request: URLRequest) async throws -> Data {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw VaultSyncTransportError.network(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw VaultSyncTransportError.invalidResponse
        }
        switch http.statusCode {
        case 200...299:
            return data
        case 401:
            throw VaultSyncTransportError.unauthorized
        case 403, 410:
            throw VaultSyncTransportError.revoked
        default:
            let message = String(data: data.prefix(256), encoding: .utf8) ?? "HTTP \(http.statusCode)"
            throw VaultSyncTransportError.httpStatus(http.statusCode, message)
        }
    }
}

private struct RosterEnvelope: Decodable {
    let entries: [VaultRosterEntry]
}

private struct LogPullEnvelope: Decodable {
    let ops: [VaultRemoteLogEntry]
    let cursor: Int64?
}

private struct LogPushOp: Encodable {
    let seq: Int64
    let prev: String
    let op: String
}

private struct LogPushRequest: Encodable {
    let ops: [LogPushOp]
}

private struct LogPushAck: Decodable {
    let cursor: Int64?
}

private struct CheckpointBody: Encodable {
    let device: String
    let seq: Int64
}

private struct CheckpointRequest: Encodable {
    let checkpoint: CheckpointBody
}

/// Durable file-backed queue of pending encrypted offline mutations.
public struct VaultOfflineQueueStore: Sendable {
    private let fileURL: URL

    public init(fileURL: URL) {
        self.fileURL = fileURL
    }

    public func load() -> [VaultOfflineMutation] {
        guard let data = try? Data(contentsOf: fileURL),
              let items = try? JSONDecoder().decode([VaultOfflineMutation].self, from: data) else {
            return []
        }
        return items
    }

    public func save(_ items: [VaultOfflineMutation]) throws {
        let dir = fileURL.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let data = try JSONEncoder().encode(items)
        try data.write(to: fileURL, options: .atomic)
    }

    public func clear() {
        try? FileManager.default.removeItem(at: fileURL)
    }
}

/// Coordinates `rightkit-sync-v2/1` sync, offline mutation queueing, conflict handling,
/// revocation wipe, and atomic `ASCredentialIdentityStore` replacement via `ProviderSyncHost`.
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultSyncController {
    public private(set) var status: VaultSyncStatus = .idle
    public private(set) var cursor: Int64 = 0
    public private(set) var rosterCursor: Int64 = 0
    public private(set) var pendingMutations: [VaultOfflineMutation] = []
    public private(set) var conflicts: [VaultSyncConflict] = []
    public private(set) var lastSyncedAt: Date?
    public private(set) var lastIdentitySyncOutcome: IdentitySyncOutcome?

    @ObservationIgnored private let transport: VaultSyncTransport
    @ObservationIgnored private let queueStore: VaultOfflineQueueStore?
    @ObservationIgnored private let syncHost: ProviderSyncHost?
    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let now: @Sendable () -> Date
    @ObservationIgnored private var credentials: VaultSyncSessionCredentials?
    @ObservationIgnored private var onApplyRemoteOps: (@Sendable ([VaultRemoteLogEntry]) async throws -> Data?)?
    @ObservationIgnored private var onRevoked: (@MainActor () async -> Void)?

    public init(
        transport: VaultSyncTransport = URLSessionVaultSyncTransport(),
        queueStore: VaultOfflineQueueStore? = nil,
        syncHost: ProviderSyncHost? = nil,
        vaultURL: URL? = nil,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.transport = transport
        self.queueStore = queueStore
        self.syncHost = syncHost
        self.vaultURL = vaultURL
        self.now = now
        self.pendingMutations = queueStore?.load() ?? []
    }

    public func configure(
        credentials: VaultSyncSessionCredentials,
        onApplyRemoteOps: (@Sendable ([VaultRemoteLogEntry]) async throws -> Data?)? = nil,
        onRevoked: (@MainActor () async -> Void)? = nil
    ) {
        self.credentials = credentials
        self.onApplyRemoteOps = onApplyRemoteOps
        self.onRevoked = onRevoked
    }

    public var isConfigured: Bool {
        credentials != nil
    }

    /// Appends an encrypted local mutation to the durable offline queue.
    public func enqueue(_ mutation: VaultOfflineMutation) {
        pendingMutations.append(mutation)
        try? queueStore?.save(pendingMutations)
        if case .synced = status {
            status = .offline(pendingCount: pendingMutations.count)
        }
    }

    /// Executes one full sync cycle using the session's active root key without exposing key bytes
    /// to the app's UI layer.
    @discardableResult
    public func syncNow(using session: VaultSessionLockController) async -> VaultSyncStatus {
        do {
            return try await session.withActiveRootKey { key in
                await self.syncNow(activeRootKey: key)
            }
        } catch {
            return await syncNow(activeRootKey: nil)
        }
    }

    #if canImport(CryptoKit)
    /// Completes pairing by configuring sync credentials and, when the pairing bundle carried a sealed
    /// vault copy and root key, enrolling them into the active session and `ProviderSyncHost`.
    public func adoptPairedAccount(_ paired: VaultPairedAccount, session: VaultSessionLockController) async throws {
        configure(
            credentials: VaultSyncSessionCredentials(
                origin: paired.origin,
                accountID: paired.accountID,
                deviceID: paired.deviceID,
                bearerToken: paired.bearerToken
            ),
            onRevoked: { [weak session] in
                try? await session?.signOut(revoked: true)
            }
        )
        if let vault = paired.sealedVault, let key = paired.rootKey {
            try await session.adoptEnrolledVault(sealedVault: vault, rootKey: key)
        }
    }
    #endif

    /// Executes one full sync cycle:
    /// 1. Check roster for revocation (wiping local store + `ASCredentialIdentityStore` if revoked).
    /// 2. Pull remote operations and detect same-record conflicts with queued local mutations.
    /// 3. Push non-conflicting local mutations and update durable offline queue.
    /// 4. Post checkpoint and atomically replace `ASCredentialIdentityStore` via `ProviderSyncHost`.
    @discardableResult
    public func syncNow(activeRootKey: Data?) async -> VaultSyncStatus {
        guard let credentials else {
            status = .error("Sync is not configured.")
            return status
        }
        status = .syncing
        do {
            let roster = try await transport.pullRoster(credentials: credentials, after: rosterCursor)
            if let maxRoster = roster.map(\.seq).max() {
                rosterCursor = max(rosterCursor, maxRoster)
            }
            if roster.contains(where: { $0.deviceID == credentials.deviceID && $0.action.lowercased() == "revoke" }) {
                await handleRevocation()
                return status
            }

            let pulled = try await transport.pullLog(credentials: credentials, after: cursor, limit: 200)
            let remoteFromOthers = pulled.entries.filter { $0.deviceID != credentials.deviceID }

            // Detect record-level conflicts between queued local mutations and remote updates.
            var newConflicts: [VaultSyncConflict] = []
            var conflictingLocalIDs = Set<String>()
            for remote in remoteFromOthers {
                guard let remoteRecord = remote.recordID else { continue }
                for local in pendingMutations where local.recordID == remoteRecord {
                    conflictingLocalIDs.insert(local.id)
                    if !conflicts.contains(where: { $0.localMutation.id == local.id && $0.remoteEntry.seq == remote.seq }) {
                        newConflicts.append(VaultSyncConflict(recordID: remoteRecord, localMutation: local, remoteEntry: remote))
                    }
                }
            }
            if !newConflicts.isEmpty {
                conflicts.append(contentsOf: newConflicts)
            }

            var updatedVaultBytes: Data?
            if !remoteFromOthers.isEmpty, let onApplyRemoteOps {
                updatedVaultBytes = try await onApplyRemoteOps(remoteFromOthers)
            }

            let pushable = pendingMutations.filter { !conflictingLocalIDs.contains($0.id) }
            var nextCursor = pulled.nextCursor
            if !pushable.isEmpty {
                let pushedCursor = try await transport.pushLog(credentials: credentials, mutations: pushable)
                nextCursor = max(nextCursor, pushedCursor)
                let pushedIDs = Set(pushable.map(\.id))
                pendingMutations.removeAll { pushedIDs.contains($0.id) }
                try? queueStore?.save(pendingMutations)
            }

            cursor = max(cursor, nextCursor)
            try await transport.putCheckpoint(credentials: credentials, cursor: cursor)

            // Atomically refresh the App Group vault copy and `ASCredentialIdentityStore`.
            if let syncHost, let activeRootKey, activeRootKey.count == 32 {
                let sealed = updatedVaultBytes ?? vaultURL.flatMap { try? Data(contentsOf: $0) }
                if let sealed {
                    lastIdentitySyncOutcome = try? await syncHost.vaultSynced(sealedVault: sealed, rootKey: activeRootKey)
                }
            }

            let timestamp = now()
            lastSyncedAt = timestamp
            if !conflicts.isEmpty {
                status = .conflict(count: conflicts.count)
            } else {
                status = .synced(at: timestamp, cursor: cursor)
            }
            return status
        } catch let error as VaultSyncTransportError {
            switch error {
            case .revoked:
                await handleRevocation()
            case .network:
                bumpRetryCounts()
                status = .offline(pendingCount: pendingMutations.count)
            case .unauthorized:
                status = .error("Sync session expired or unauthorized.")
            case .httpStatus(let code, let message):
                status = .error("Sync server error (\(code)): \(message)")
            case .invalidOrigin, .invalidResponse:
                status = .error("Sync server returned an invalid response.")
            }
            return status
        } catch {
            status = .error("Sync failed: \(error.localizedDescription)")
            return status
        }
    }

    /// Resolves a surfaced conflict by keeping the local mutation, accepting remote, or keeping both.
    public func resolveConflict(id: String, resolution: VaultConflictResolution) {
        guard let index = conflicts.firstIndex(where: { $0.id == id }) else { return }
        let conflict = conflicts.remove(at: index)
        switch resolution {
        case .keepLocal:
            // Local mutation remains queued for next push.
            break
        case .keepRemote:
            pendingMutations.removeAll { $0.id == conflict.localMutation.id }
            try? queueStore?.save(pendingMutations)
        case .keepBoth:
            // Re-id the local mutation so it pushes as a distinct record on next sync.
            if let localIdx = pendingMutations.firstIndex(where: { $0.id == conflict.localMutation.id }) {
                let old = pendingMutations[localIdx]
                pendingMutations[localIdx] = VaultOfflineMutation(
                    id: UUID().uuidString,
                    recordID: "\(old.recordID)-conflict",
                    seq: old.seq,
                    prevHash: old.prevHash,
                    opCiphertextBase64: old.opCiphertextBase64,
                    createdAt: old.createdAt,
                    retryCount: 0
                )
                try? queueStore?.save(pendingMutations)
            }
        }
        if conflicts.isEmpty {
            if let lastSyncedAt {
                status = .synced(at: lastSyncedAt, cursor: cursor)
            } else {
                status = .idle
            }
        } else {
            status = .conflict(count: conflicts.count)
        }
    }

    /// Clears queued offline mutations and resets sync state (e.g. on sign-out).
    public func reset() {
        pendingMutations = []
        conflicts = []
        cursor = 0
        rosterCursor = 0
        credentials = nil
        lastSyncedAt = nil
        queueStore?.clear()
        status = .idle
    }

    private func handleRevocation() async {
        pendingMutations = []
        conflicts = []
        queueStore?.clear()
        status = .revoked
        if let syncHost {
            lastIdentitySyncOutcome = try? await syncHost.signedOut()
        }
        await onRevoked?()
    }

    private func bumpRetryCounts() {
        for idx in pendingMutations.indices {
            pendingMutations[idx].retryCount += 1
        }
        try? queueStore?.save(pendingMutations)
    }
}
#endif
