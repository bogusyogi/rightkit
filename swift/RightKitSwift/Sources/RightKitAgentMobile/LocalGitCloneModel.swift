#if !os(watchOS)
import Foundation
import Observation
import RightKitFS

@MainActor
@Observable
public final class LocalGitCloneModel {
    public private(set) var isCloning = false
    public private(set) var error: String?
    public private(set) var progress: LocalGitProgress?
    public private(set) var activeOperationId: String?
    public private(set) var wasCancelled = false

    private let git: LocalGitService

    public init(git: LocalGitService) {
        self.git = git
    }

    /// A clone needs a remote, a signed-in GitHub account and no clone already running.
    public func canClone(remoteURL: String, isConnected: Bool) -> Bool {
        !isCloning && isConnected && !remoteURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public static func workspaceName(typed: String, remoteURL: String) -> String {
        let trimmed = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        let lastComponent = remoteURL.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "/").last.map(String.init) ?? "repository"
        return lastComponent.hasSuffix(".git") ? String(lastComponent.dropLast(4)) : lastComponent
    }

    public func clone(
        remoteURL: String,
        token: @MainActor () async throws -> String,
        destination: () throws -> URL,
        discard: () -> Void
    ) async -> Bool {
        isCloning = true
        error = nil
        wasCancelled = false
        progress = nil
        let operationId = UUID().uuidString
        activeOperationId = operationId
        let git = self.git
        let poller = Task {
            while !Task.isCancelled {
                if let value = try? await git.progress(operationId: operationId) { progress = value }
                try? await Task.sleep(for: .milliseconds(200))
            }
        }
        defer {
            poller.cancel()
            activeOperationId = nil
            isCloning = false
        }
        do {
            let credential = try await token()
            let workspace = try destination()
            _ = try await git.clone(
                remoteURL: remoteURL,
                token: credential,
                workspace: workspace,
                operationId: operationId
            )
            return true
        } catch {
            discard()
            let message = describe(error)
            if message == "Cancelled by user." {
                wasCancelled = true
            } else {
                self.error = message
            }
            return false
        }
    }

    /// Creates a workspace for the clone, records where it came from and removes it again when the clone fails.
    /// Returns it on success.
    public func cloneIntoNewWorkspace(
        remoteURL: String,
        workspaces: LocalWorkspaceStore,
        named name: () -> String,
        creationFailureMessage: String,
        token: @MainActor () async throws -> String
    ) async -> LocalWorkspace? {
        let remoteURL = remoteURL.trimmingCharacters(in: .whitespacesAndNewlines)
        var workspace: LocalWorkspace?
        let succeeded = await clone(
            remoteURL: remoteURL,
            token: token,
            destination: {
                guard let created = workspaces.create(named: name()) else {
                    throw WorkspaceCreationFailure(message: workspaces.lastError ?? creationFailureMessage)
                }
                workspace = created
                return workspaces.url(for: created)
            },
            discard: { if let workspace { workspaces.delete(workspace) } }
        )
        guard succeeded, let workspace else { return nil }
        workspaces.setSource(remoteURL, for: workspace)
        return workspaces.workspaces.first { $0.id == workspace.id }
    }

    public func cancel(_ operationId: String) async {
        try? await git.cancel(operationId: operationId)
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }
}

private struct WorkspaceCreationFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}
#endif
