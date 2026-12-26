#if !os(watchOS)
import Foundation

extension LocalGitService {
    public func status(workspace: URL) async throws -> LocalGitStatus {
        try await executeStatus(Request(operation: "status", workspaceRoot: workspace.path))
    }

    public func diff(workspace: URL) async throws -> String {
        let data = try await execute(Request(operation: "diff", workspaceRoot: workspace.path))
        let envelope = try JSONDecoder().decode(DiffEnvelope.self, from: data)
        guard envelope.ok, let value = envelope.value else {
            throw Failure.runtime(envelope.error ?? "Could not read Git diff.")
        }
        return value.diff
    }

    public func clone(
        remoteURL: String,
        token: String,
        workspace: URL,
        operationId: String? = nil
    ) async throws -> LocalGitStatus {
        try await executeStatus(Request(
            operation: "clone",
            workspaceRoot: workspace.path,
            remoteURL: remoteURL,
            token: token,
            operationId: operationId
        ))
    }

    public func pull(workspace: URL, token: String, operationId: String? = nil) async throws {
        _ = try await execute(Request(
            operation: "pull",
            workspaceRoot: workspace.path,
            token: token,
            operationId: operationId
        ))
    }

    public func stage(paths: [String], workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "stage",
            workspaceRoot: workspace.path,
            paths: paths
        ))
    }

    public func commit(
        message: String,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws {
        _ = try await execute(Request(
            operation: "commit",
            workspaceRoot: workspace.path,
            message: message,
            authorName: authorName,
            authorEmail: authorEmail
        ))
    }

    public func push(workspace: URL, token: String, operationId: String? = nil) async throws {
        _ = try await execute(Request(
            operation: "push",
            workspaceRoot: workspace.path,
            token: token,
            operationId: operationId
        ))
    }

    public func createBranch(_ branch: String, workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "createBranch",
            workspaceRoot: workspace.path,
            branch: branch
        ))
    }

    public func switchBranch(_ branch: String, workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "switchBranch",
            workspaceRoot: workspace.path,
            branch: branch
        ))
    }

    public func deleteBranch(_ branch: String, force: Bool = false, workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "deleteBranch",
            workspaceRoot: workspace.path,
            branch: branch,
            force: force
        ))
    }

    public func fetch(
        remote: String = "origin",
        token: String,
        workspace: URL,
        operationId: String? = nil
    ) async throws -> LocalGitFetchResult {
        let data = try await execute(Request(
            operation: "fetch",
            workspaceRoot: workspace.path,
            token: token,
            remote: remote,
            operationId: operationId
        ))
        let envelope = try JSONDecoder().decode(FetchEnvelope.self, from: data)
        guard envelope.ok, let value = envelope.value else {
            throw Failure.runtime(envelope.error ?? "Could not fetch remote.")
        }
        return value
    }

    public func discover(workspace: URL) async throws -> LocalGitDiscovery {
        let data = try await execute(Request(operation: "discover", workspaceRoot: workspace.path))
        let envelope = try JSONDecoder().decode(DiscoveryEnvelope.self, from: data)
        guard envelope.ok, let value = envelope.value else {
            throw Failure.runtime(envelope.error ?? "Could not discover repository.")
        }
        return value
    }

    public func unstage(paths: [String], workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "unstage",
            workspaceRoot: workspace.path,
            paths: paths
        ))
    }

    public func discard(paths: [String], workspace: URL) async throws {
        _ = try await execute(Request(
            operation: "discard",
            workspaceRoot: workspace.path,
            paths: paths
        ))
    }

    public func lfsScan(workspace: URL) async throws -> LocalGitLFSScan {
        try await executeTyped(
            Request(operation: "lfsScan", workspaceRoot: workspace.path),
            failure: "Could not scan Git LFS pointers."
        )
    }

    public func lfsCandidates(
        minBytes: UInt64 = 5 * 1024 * 1024,
        workspace: URL
    ) async throws -> LocalGitLFSCandidates {
        try await executeTyped(
            Request(
                operation: "lfsCandidates",
                workspaceRoot: workspace.path,
                minBytes: minBytes
            ),
            failure: "Could not scan Git LFS candidates."
        )
    }

    public func lfsTrack(
        paths: [String],
        maxBytes: UInt64,
        workspace: URL
    ) async throws -> LocalGitLFSTrackResult {
        try await executeTyped(
            Request(
                operation: "lfsTrack",
                workspaceRoot: workspace.path,
                paths: paths,
                maxBytes: maxBytes
            ),
            failure: "Could not track files with Git LFS."
        )
    }

    public func lfsFetch(
        paths: [String],
        maxBytes: UInt64,
        remote: String = "origin",
        token: String,
        workspace: URL
    ) async throws -> LocalGitLFSFetchResult {
        try await executeTyped(
            Request(
                operation: "lfsFetch",
                workspaceRoot: workspace.path,
                token: token,
                paths: paths,
                remote: remote,
                maxBytes: maxBytes
            ),
            failure: "Could not hydrate Git LFS files."
        )
    }

    public func stageHunk(path: String, patch: String, workspace: URL) async throws {
        try await executeAck(
            Request(operation: "stageHunk", workspaceRoot: workspace.path, paths: [path], patch: patch),
            failure: "Could not stage the hunk."
        )
    }

    public func merge(
        branch: String,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws -> LocalGitMergeResult {
        try await executeTyped(
            Request(
                operation: "merge",
                workspaceRoot: workspace.path,
                authorName: authorName,
                authorEmail: authorEmail,
                branch: branch
            ),
            failure: "Could not merge."
        )
    }

    public func conflicts(workspace: URL) async throws -> LocalGitConflictState {
        try await executeTyped(
            Request(operation: "conflicts", workspaceRoot: workspace.path),
            failure: "Could not read conflicts."
        )
    }

    public func resolve(
        path: String,
        resolution: String,
        content: String? = nil,
        workspace: URL
    ) async throws {
        try await executeAck(
            Request(
                operation: "resolve",
                workspaceRoot: workspace.path,
                paths: [path],
                resolution: resolution,
                content: content
            ),
            failure: "Could not resolve the conflict."
        )
    }

    public func mergeContinue(
        message: String? = nil,
        authorName: String,
        authorEmail: String,
        workspace: URL
    ) async throws {
        try await executeAck(
            Request(
                operation: "mergeContinue",
                workspaceRoot: workspace.path,
                message: message,
                authorName: authorName,
                authorEmail: authorEmail
            ),
            failure: "Could not complete the merge."
        )
    }

    public func mergeAbort(workspace: URL) async throws {
        try await executeAck(
            Request(operation: "mergeAbort", workspaceRoot: workspace.path),
            failure: "Could not abort the merge."
        )
    }
}
#endif
