#if !os(watchOS)
import Foundation

/// A merge or rebase stopped part way, by the engine's name for it.
public enum LocalGitOperation: String, Sendable {
    case merge, rebase
}

public struct LocalGitStatus: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Identifiable, Sendable {
        public let path: String
        public let index: String?
        public let worktree: String?
        public var id: String { path }
    }

    public let branch: String?
    public let remoteURL: String?
    public let clean: Bool
    public let entries: [Entry]
    public let branches: [String]
    public let repoState: String?

    public var operationInProgress: LocalGitOperation? { repoState.flatMap(LocalGitOperation.init(rawValue:)) }

    /// Every branch except the checked-out one.
    public var otherBranches: [String] { branches.filter { $0 != branch } }

    func withoutUntrackedRuntimeFiles(in runtimeDirectory: String, listedFiles: [String]) -> LocalGitStatus {
        let visible = entries.filter {
            !(($0.path.hasPrefix(runtimeDirectory) || listedFiles.contains($0.path))
              && $0.index == nil && $0.worktree == "untracked")
        }
        return LocalGitStatus(branch: branch, remoteURL: remoteURL, clean: visible.isEmpty,
                              entries: visible, branches: branches, repoState: repoState)
    }
}

public actor LocalGitService {
    private let engine: LocalGitEngine
    private let runtimeDirectory: String
    private let runtimeFiles: [String]

    public init(engine: LocalGitEngine, runtimeDirectory: String, runtimeFiles: [String] = []) {
        self.engine = engine
        self.runtimeDirectory = runtimeDirectory
        self.runtimeFiles = runtimeFiles
    }

    public enum Failure: Error, LocalizedError {
        case request(String)
        case runtime(String)

        public var errorDescription: String? {
            switch self {
            case .request(let message), .runtime(let message): return message
            }
        }
    }

    struct Request: Encodable, Sendable {
        let operation: String
        let workspaceRoot: String
        var remoteURL: String?
        var token: String?
        var paths: [String]?
        var message: String?
        var authorName: String?
        var authorEmail: String?
        var branch: String?
        var remote: String?
        var force: Bool?
        var maxBytes: UInt64?
        var minBytes: UInt64?
        var sha: String?
        var tag: String?
        var resolution: String?
        var content: String?
        var onto: String?
        var operationId: String?
        var skip: Int?
        var limit: Int?
        var stashIndex: Int?
        var includeUntracked: Bool?
        var patch: String?
    }

    private struct AckEnvelope: Decodable {
        let ok: Bool
        let error: String?
    }

    private struct Envelope: Decodable {
        let ok: Bool
        let value: LocalGitStatus?
        let error: String?
    }

    struct DiffEnvelope: Decodable {
        let ok: Bool
        let value: LocalGitDiffValue?
        let error: String?
    }

    struct DiscoveryEnvelope: Decodable {
        let ok: Bool
        let value: LocalGitDiscovery?
        let error: String?
    }

    struct FetchEnvelope: Decodable {
        let ok: Bool
        let value: LocalGitFetchResult?
        let error: String?
    }

    private struct TypedEnvelope<Value: Decodable>: Decodable {
        let ok: Bool
        let value: Value?
        let error: String?
    }

    func executeAck(_ request: Request, failure: String) async throws {
        let data = try await execute(request)
        let envelope = try JSONDecoder().decode(AckEnvelope.self, from: data)
        guard envelope.ok else { throw Failure.runtime(envelope.error ?? failure) }
    }

    func executeStatus(_ request: Request) async throws -> LocalGitStatus {
        let data = try await execute(request)
        let envelope = try JSONDecoder().decode(Envelope.self, from: data)
        guard envelope.ok, let status = envelope.value else {
            throw Failure.runtime(envelope.error ?? "Git operation failed.")
        }
        return status.withoutUntrackedRuntimeFiles(in: runtimeDirectory, listedFiles: runtimeFiles)
    }

    func executeTyped<Value: Decodable>(
        _ request: Request,
        failure: String
    ) async throws -> Value {
        let data = try await execute(request)
        let envelope = try JSONDecoder().decode(TypedEnvelope<Value>.self, from: data)
        guard envelope.ok, let value = envelope.value else {
            throw Failure.runtime(envelope.error ?? failure)
        }
        return value
    }

    private nonisolated static func decodeTyped<Value: Decodable>(_ data: Data, failure: String) throws -> Value {
        let envelope = try JSONDecoder().decode(TypedEnvelope<Value>.self, from: data)
        guard envelope.ok, let value = envelope.value else {
            throw Failure.runtime(envelope.error ?? failure)
        }
        return value
    }

    private nonisolated func executeSync(_ request: Request) -> Data {
        guard let payload = try? JSONEncoder().encode(request),
              let json = String(data: payload, encoding: .utf8) else {
            return Data(#"{"ok":false,"error":"Git request was not UTF-8."}"#.utf8)
        }
        let pointer = json.withCString { engine.execute($0) }
        guard let pointer else {
            return Data(#"{"ok":false,"error":"Git runtime returned no result."}"#.utf8)
        }
        let result = Data(String(cString: pointer).utf8)
        engine.release(pointer)
        return result
    }

    func execute(_ request: Request) async throws -> Data {
        let payload = try JSONEncoder().encode(request)
        guard let json = String(data: payload, encoding: .utf8) else {
            throw Failure.request("Git request was not UTF-8.")
        }
        let engine = self.engine
        return try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let pointer = json.withCString { engine.execute($0) }
                guard let pointer else {
                    continuation.resume(throwing: Failure.runtime("Git runtime returned no result."))
                    return
                }
                let result = Data(String(cString: pointer).utf8)
                engine.release(pointer)
                continuation.resume(returning: result)
            }
        }
    }
}

extension LocalGitService {
    public func rebase(
        onto: String,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws -> LocalGitMergeResult {
        try await executeTyped(
            Request(
                operation: "rebase",
                workspaceRoot: workspace.path,
                authorName: authorName,
                authorEmail: authorEmail,
                onto: onto
            ),
            failure: "Could not rebase."
        )
    }

    public func rebaseContinue(
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws -> LocalGitMergeResult {
        try await executeTyped(
            Request(
                operation: "rebaseContinue",
                workspaceRoot: workspace.path,
                authorName: authorName,
                authorEmail: authorEmail
            ),
            failure: "Could not continue the rebase."
        )
    }

    public func rebaseAbort(workspace: URL) async throws {
        try await executeAck(
            Request(operation: "rebaseAbort", workspaceRoot: workspace.path),
            failure: "Could not abort the rebase."
        )
    }

    public func stashList(workspace: URL) async throws -> [LocalGitStash] {
        try await executeTyped(
            Request(operation: "stashList", workspaceRoot: workspace.path),
            failure: "Could not list stashes."
        )
    }

    public func stashCreate(
        message: String? = nil,
        includeUntracked: Bool = false,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws {
        try await executeAck(
            Request(
                operation: "stashCreate",
                workspaceRoot: workspace.path,
                message: message,
                authorName: authorName,
                authorEmail: authorEmail,
                includeUntracked: includeUntracked
            ),
            failure: "Could not stash changes."
        )
    }

    public func stashApply(index: Int, workspace: URL) async throws {
        try await executeAck(
            Request(operation: "stashApply", workspaceRoot: workspace.path, stashIndex: index),
            failure: "Could not apply the stash."
        )
    }

    public func stashDrop(index: Int, workspace: URL) async throws {
        try await executeAck(
            Request(operation: "stashDrop", workspaceRoot: workspace.path, stashIndex: index),
            failure: "Could not drop the stash."
        )
    }

    public func revert(
        sha: String,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws {
        try await executeAck(
            Request(
                operation: "revert",
                workspaceRoot: workspace.path,
                authorName: authorName,
                authorEmail: authorEmail,
                sha: sha
            ),
            failure: "Could not revert the commit."
        )
    }

    public func tags(workspace: URL) async throws -> [LocalGitTag] {
        try await executeTyped(
            Request(operation: "tagList", workspaceRoot: workspace.path),
            failure: "Could not list tags."
        )
    }

    public func createTag(
        _ tag: String,
        sha: String? = nil,
        message: String? = nil,
        authorName: String? = nil,
        authorEmail: String? = nil,
        workspace: URL
    ) async throws {
        let note = (message?.isEmpty ?? true) ? nil : message
        try await executeAck(
            Request(
                operation: "tagCreate",
                workspaceRoot: workspace.path,
                message: note,
                authorName: authorName,
                authorEmail: authorEmail,
                sha: sha,
                tag: tag
            ),
            failure: "Could not create the tag."
        )
    }

    public func deleteTag(_ tag: String, workspace: URL) async throws {
        try await executeAck(
            Request(operation: "tagDelete", workspaceRoot: workspace.path, tag: tag),
            failure: "Could not delete the tag."
        )
    }

    public func pushTag(_ tag: String, token: String, workspace: URL) async throws {
        try await executeAck(
            Request(operation: "tagPush", workspaceRoot: workspace.path, token: token, tag: tag),
            failure: "Could not push the tag."
        )
    }

    public func log(skip: Int = 0, limit: Int = 30, workspace: URL) async throws -> LocalGitLog {
        try await executeTyped(
            Request(operation: "log", workspaceRoot: workspace.path, skip: skip, limit: limit),
            failure: "Could not read history."
        )
    }

    public func commitDetail(sha: String, workspace: URL) async throws -> LocalGitCommitDetail {
        try await executeTyped(
            Request(operation: "commitDetail", workspaceRoot: workspace.path, sha: sha),
            failure: "Could not read the commit."
        )
    }

    public nonisolated func progress(operationId: String) async throws -> LocalGitProgress {
        try Self.decodeTyped(
            executeSync(Request(operation: "progress", workspaceRoot: "/", operationId: operationId)),
            failure: "Could not read Git progress."
        )
    }

    public nonisolated func cancel(operationId: String) async throws {
        struct Cancelled: Decodable { let cancelled: Bool }
        let _: Cancelled = try Self.decodeTyped(
            executeSync(Request(operation: "cancel", workspaceRoot: "/", operationId: operationId)),
            failure: "Could not cancel the Git operation."
        )
    }
}

struct LocalGitDiffValue: Decodable {
    let diff: String
}
#endif
