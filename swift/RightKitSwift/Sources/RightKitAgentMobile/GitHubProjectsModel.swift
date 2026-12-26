#if !os(watchOS)
// The repository screen's rules: when the list loads, how signing in goes and one clone at a time.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitCredentials
import RightKitFS
import RightKitGitHub

extension GitHubAccountStore {
    /// True when there is nothing to list because the app is installed on no repository.
    public var needsAppInstallation: Bool { !isLoading && repositories.isEmpty && installationCount == 0 }
}

/// The words the model reports; the host supplies them.
public struct GitHubProjectsMessages: Sendable {
    public var workspaceCreationFailed: String
    public var cloned: @Sendable (_ repository: String, _ workspace: String) -> String

    public init(
        workspaceCreationFailed: String,
        cloned: @escaping @Sendable (_ repository: String, _ workspace: String) -> String
    ) {
        self.workspaceCreationFailed = workspaceCreationFailed
        self.cloned = cloned
    }
}

@MainActor
@Observable
public final class GitHubProjectsModel {
    public private(set) var isConnecting = false
    public private(set) var cloningRepositoryID: Int64?
    public private(set) var message: String?

    @ObservationIgnored private let cloner: LocalGitCloneModel
    @ObservationIgnored private let messages: GitHubProjectsMessages

    public init(git: LocalGitService, messages: GitHubProjectsMessages) {
        cloner = LocalGitCloneModel(git: git)
        self.messages = messages
    }

    public var isCloning: Bool { cloningRepositoryID != nil }

    public func canConnect(token: String) -> Bool {
        !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !isConnecting
    }

    /// The error to show: the account's before the model's own message.
    public func notice(_ github: GitHubAccountStore) -> String? { github.lastError ?? message }

    public func loadIfEmpty(_ github: GitHubAccountStore, gate: AppLockGate) async {
        if github.isConnected && github.repositories.isEmpty {
            await github.loadRepositories(gate: gate)
        }
    }

    public func refresh(_ github: GitHubAccountStore, gate: AppLockGate) async {
        if github.isConnected { await github.loadRepositories(gate: gate) }
    }

    public func signIn(_ github: GitHubAccountStore, gate: AppLockGate) async {
        await connecting {
            try await github.signInWithGitHub()
            await github.loadRepositories(gate: gate)
        }
    }

    /// `connected` runs once the token is accepted (clear the typed token there).
    public func connect(
        token: String, _ github: GitHubAccountStore, gate: AppLockGate, connected: @MainActor () -> Void
    ) async {
        await connecting {
            try await github.connect(token: token)
            connected()
            await github.loadRepositories(gate: gate)
        }
    }

    /// Clones into a new workspace named after the repository. Ignored while another clone runs.
    public func clone(
        _ repository: GitHubRepository, _ github: GitHubAccountStore,
        workspaces: LocalWorkspaceStore, gate: AppLockGate
    ) async {
        guard !isCloning else { return }
        cloningRepositoryID = repository.id
        message = nil
        defer { cloningRepositoryID = nil }
        let workspace = await cloner.cloneIntoNewWorkspace(
            remoteURL: repository.cloneURL,
            workspaces: workspaces,
            named: { repository.name },
            creationFailureMessage: messages.workspaceCreationFailed,
            token: { try await github.token(gate: gate) }
        )
        guard let workspace else {
            message = cloner.error
            return
        }
        message = messages.cloned(repository.fullName, workspace.name)
    }

    private func connecting(_ work: @MainActor () async throws -> Void) async {
        isConnecting = true
        defer { isConnecting = false }
        do {
            try await work()
        } catch {
            message = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }
}
#endif
#endif
