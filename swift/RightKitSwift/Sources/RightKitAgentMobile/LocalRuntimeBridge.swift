#if !os(watchOS)
import Foundation

public enum LocalRuntimeBridgeError: Error, LocalizedError {
    case encoding(String)
    case call(String)

    public var errorDescription: String? {
        switch self {
        case .encoding(let message): return "Could not encode bridge request: \(message)"
        case .call(let message): return "Local runtime bridge call failed: \(message)"
        }
    }
}

public struct LocalRuntimeBridge: Sendable {
    private let engine: LocalAgentEngine

    public init(engine: LocalAgentEngine) {
        self.engine = engine
    }

    private func call<Request: Encodable>(
        _ request: Request,
        _ fn: @escaping LocalAgentEngine.JSONCall
    ) async throws -> sending Any? {
        let payload: Data
        do {
            payload = try JSONEncoder().encode(request)
        } catch {
            throw LocalRuntimeBridgeError.encoding(error.localizedDescription)
        }
        guard let requestJSON = String(data: payload, encoding: .utf8) else {
            throw LocalRuntimeBridgeError.encoding("request was not valid UTF-8")
        }

        let responseJSON: String? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let result = requestJSON.withCString { cString -> String? in
                    guard let raw = fn(cString) else { return nil }
                    defer { engine.stringFree(raw) }
                    return String(cString: raw)
                }
                continuation.resume(returning: result)
            }
        }

        guard let responseJSON,
            let data = responseJSON.data(using: .utf8),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            throw LocalRuntimeBridgeError.call("bridge call returned no response")
        }
        guard let ok = object["ok"] as? Bool else {
            throw LocalRuntimeBridgeError.call("malformed bridge response: missing 'ok'")
        }
        guard ok else {
            throw LocalRuntimeBridgeError.call(object["error"] as? String ?? "unknown error")
        }
        return object["value"]
    }

    public struct SkillsCatalogRoot: Encodable {
        public var scope: String
        public var path: String

        public init(scope: String, path: String) {
            self.scope = scope
            self.path = path
        }
    }

    public struct BackgroundSyncTarget: Encodable, Sendable {
        public var workspaceRoot: String
        public var remote: String?
        public var token: String?

        public init(workspaceRoot: String, remote: String? = nil, token: String? = nil) {
            self.workspaceRoot = workspaceRoot
            self.remote = remote
            self.token = token
        }
    }
}

extension LocalRuntimeBridge {
    public func forkConversation(
        storageDir: String, parentSessionId: String,
        checkpointJson: String, label: String, keepUserTurns: Int? = nil
    ) async throws -> sending [String: Any] {
        struct Request: Encodable {
            let storageDir, parentSessionId, checkpointJson, label: String
            let keepUserTurns: Int?
        }
        let value = try await call(Request(storageDir: storageDir, parentSessionId: parentSessionId,
            checkpointJson: checkpointJson, label: label, keepUserTurns: keepUserTurns), engine.conversationFork)
        guard let branch = value as? [String: Any] else { throw LocalRuntime.Failure.encoding("Missing fork result") }
        return branch
    }

    public func provisionCloudWorkspace(
        sessionId: String, target: String, baseUrl: String?, credential: String?
    ) async throws -> sending Any? {
        struct Request: Encodable {
            let sessionId, target: String
            let baseUrl, credential: String?
        }
        return try await call(
            Request(sessionId: sessionId, target: target, baseUrl: baseUrl, credential: credential),
            engine.cloudProvisionWorkspace
        )
    }

    public func startCloudRun(
        sessionId: String, target: String, runId: String, workspaceId: String
    ) async throws -> sending Any? {
        struct Request: Encodable { let sessionId, target, runId, workspaceId: String }
        return try await call(
            Request(sessionId: sessionId, target: target, runId: runId, workspaceId: workspaceId),
            engine.cloudStartRun
        )
    }

    public func resumeCloudEventsSince(
        sessionId: String, target: String, runId: String, sinceCursor: Int64
    ) async throws -> sending [Any] {
        struct Request: Encodable {
            let sessionId, target, runId: String
            let sinceCursor: Int64
        }
        let value = try await call(
            Request(sessionId: sessionId, target: target, runId: runId, sinceCursor: sinceCursor),
            engine.cloudResumeEventsSince
        )
        return (value as? [Any]) ?? []
    }

    public func beginHandoff(sessionId: String, source: String, destination: String)
        async throws {
        struct Request: Encodable { let sessionId, source, destination: String }
        _ = try await call(
            Request(sessionId: sessionId, source: source, destination: destination),
            engine.handoffBegin
        )
    }

    public func confirmHandoffQuiesced(sessionId: String, source: String) async throws {
        struct Request: Encodable { let sessionId, source: String }
        _ = try await call(
            Request(sessionId: sessionId, source: source), engine.handoffConfirmQuiesced)
    }

    public func isHandoffInFlight(sessionId: String) async throws -> Bool {
        struct Request: Encodable { let sessionId: String }
        let value = try await call(Request(sessionId: sessionId), engine.handoffIsInFlight)
        return (value as? Bool) ?? false
    }

    public func clearHandoff(sessionId: String) async throws {
        struct Request: Encodable { let sessionId: String }
        _ = try await call(Request(sessionId: sessionId), engine.handoffClear)
    }

    public struct SessionPackageExportRequest: Encodable {
        let storageDir, sessionId: String
        let sinceCursor: Int64?
        let workspaceName: String
        let workspaceIdentityKey: String?
        let sourceTarget: String
        let hostLabel: String?
        let exportedAtMs: UInt64

        public init(
            storageDir: String, sessionId: String, sinceCursor: Int64?, workspaceName: String,
            workspaceIdentityKey: String?, sourceTarget: String, hostLabel: String?, exportedAtMs: UInt64
        ) {
            self.storageDir = storageDir
            self.sessionId = sessionId
            self.sinceCursor = sinceCursor
            self.workspaceName = workspaceName
            self.workspaceIdentityKey = workspaceIdentityKey
            self.sourceTarget = sourceTarget
            self.hostLabel = hostLabel
            self.exportedAtMs = exportedAtMs
        }
    }

    public func exportSessionPackage(_ request: SessionPackageExportRequest) async throws -> sending Any? {
        try await call(request, engine.sessionPackageExport)
    }

    public func decodeSessionPackage(packageJson: String) async throws -> sending Any? {
        struct Request: Encodable { let package: String }
        return try await call(Request(package: packageJson), engine.sessionPackageDecode)
    }

    public func resumeHandoffAtDestination(
        sessionId: String, destination: String, packageJson: String
    ) async throws -> sending Any? {
        struct Request: Encodable { let sessionId, destination, package: String }
        return try await call(
            Request(sessionId: sessionId, destination: destination, package: packageJson),
            engine.handoffResumeAtDestination
        )
    }

    public func listMemories(storageDir: String, scope: String?) async throws -> sending [Any] {
        struct Request: Encodable {
            let storageDir: String
            let scope: String?
        }
        let value = try await call(
            Request(storageDir: storageDir, scope: scope), engine.memoryList)
        return (value as? [Any]) ?? []
    }

    public func deleteMemory(storageDir: String, id: String) async throws -> Bool {
        struct Request: Encodable { let storageDir, id: String }
        let value = try await call(
            Request(storageDir: storageDir, id: id), engine.memoryDelete)
        return (value as? Bool) ?? false
    }

    public func writeMemory(storageDir: String, id: String, content: String, createdAt: String) async throws {
        struct Request: Encodable { let storageDir, id, content, createdAt: String }
        _ = try await call(
            Request(storageDir: storageDir, id: id, content: content, createdAt: createdAt),
            engine.memoryWrite
        )
    }

    public func pinMemory(storageDir: String, id: String, pinned: Bool) async throws {
        struct Request: Encodable { let storageDir, id: String; let pinned: Bool }
        _ = try await call(Request(storageDir: storageDir, id: id, pinned: pinned), engine.memorySetPinned)
    }

    public func readAuditLog(storageDir: String, sessionId: String) async throws -> [LocalAuditEvent] {
        struct Request: Encodable { let storageDir, sessionId: String }
        let value = try await call(
            Request(storageDir: storageDir, sessionId: sessionId), engine.auditLogRead)
        guard let value, JSONSerialization.isValidJSONObject(value) else { return [] }
        let data = try JSONSerialization.data(withJSONObject: value)
        return try JSONDecoder().decode([LocalAuditEvent].self, from: data)
    }
}

extension LocalRuntimeBridge {
    public func listSkillsCatalog(roots: [SkillsCatalogRoot]) async throws -> sending [Any] {
        struct Request: Encodable { let roots: [SkillsCatalogRoot] }
        let value = try await call(Request(roots: roots), engine.skillsCatalogList)
        return (value as? [Any]) ?? []
    }

    public func searchSkillsCatalog(roots: [SkillsCatalogRoot], query: String) async throws
        -> sending [Any] {
        struct Request: Encodable {
            let roots: [SkillsCatalogRoot]
            let query: String
        }
        let value = try await call(
            Request(roots: roots, query: query), engine.skillsCatalogSearch)
        return (value as? [Any]) ?? []
    }

    public func pinMessage(
        storageDir: String, sessionId: String, messageId: String, pinnedAt: String
    ) async throws {
        struct Request: Encodable { let storageDir, sessionId, messageId, pinnedAt: String }
        _ = try await call(
            Request(
                storageDir: storageDir, sessionId: sessionId, messageId: messageId, pinnedAt: pinnedAt),
            engine.pinnedContextPin
        )
    }

    public func unpinMessage(storageDir: String, sessionId: String, messageId: String)
        async throws -> Bool {
        struct Request: Encodable { let storageDir, sessionId, messageId: String }
        let value = try await call(
            Request(storageDir: storageDir, sessionId: sessionId, messageId: messageId),
            engine.pinnedContextUnpin
        )
        return (value as? Bool) ?? false
    }

    public func listPinnedContext(storageDir: String, sessionId: String) async throws -> sending [Any] {
        struct Request: Encodable { let storageDir, sessionId: String }
        let value = try await call(
            Request(storageDir: storageDir, sessionId: sessionId), engine.pinnedContextList)
        return (value as? [Any]) ?? []
    }

    public func runBackgroundSync(
        syncId: String, targets: [BackgroundSyncTarget], deadlineMs: UInt64
    ) async throws -> sending Any? {
        struct Request: Encodable {
            let syncId: String
            let targets: [BackgroundSyncTarget]
            let deadlineMs: UInt64
        }
        return try await call(
            Request(syncId: syncId, targets: targets, deadlineMs: deadlineMs),
            engine.backgroundSyncRun
        )
    }

    public func cancelBackgroundSync(syncId: String) -> Bool {
        syncId.withCString { engine.backgroundSyncCancel($0) } == 1
    }
}

public struct LocalAuditEvent: Decodable, Identifiable, Sendable {
    public let recordedAtMs: UInt64
    public let kind: String
    public let toolName: String?
    public let outcome: String?
    public let rule: String?
    public let approved: Bool?
    public let ok: Bool?
    public let preview: String?
    public let droppedCount: Int?
    public let bytesTruncated: UInt64?

    public var index = 0

    public var id: String { "\(recordedAtMs)-\(kind)-\(index)" }

    enum CodingKeys: String, CodingKey {
        case recordedAtMs, kind, toolName, outcome, rule, approved, ok, preview, droppedCount, bytesTruncated
    }
}

extension LocalAuditEvent {
    public enum ApprovalOutcome: Equatable, Sendable {
        case approved, denied
        /// The outcome in the engine's own word.
        case reported(String)
    }

    /// What the entry records, whichever name the engine version used for it.
    public enum Event: Equatable, Sendable {
        case sessionStarted
        case turnSubmitted(preview: String?)
        case toolApproval(tool: String?, outcome: ApprovalOutcome)
        case toolCall(tool: String?, succeeded: Bool)
        case budgetExceeded
        case contextCompacted(dropped: Int)
        case turnInterrupted
        case journalRepaired
        case unknown(kind: String)
    }

    public var event: Event {
        switch kind {
        case "sessionStarted": return .sessionStarted
        case "turnSubmitted": return .turnSubmitted(preview: preview)
        case "toolApproval", "approvalResolved":
            return .toolApproval(
                tool: toolName, outcome: outcome.map(ApprovalOutcome.reported) ?? (approved == true ? .approved : .denied))
        case "toolInvoked", "toolCall": return .toolCall(tool: toolName, succeeded: ok != false)
        case "budgetExceeded": return .budgetExceeded
        case "compactionOccurred", "contextCompacted": return .contextCompacted(dropped: droppedCount ?? 0)
        case "turnInterrupted": return .turnInterrupted
        case "journalRepaired": return .journalRepaired
        default: return .unknown(kind: kind)
        }
    }
}
#endif
