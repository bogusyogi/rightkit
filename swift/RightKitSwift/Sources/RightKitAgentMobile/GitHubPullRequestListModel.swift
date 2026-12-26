#if !os(watchOS)
import Foundation
import Observation
import RightKitGitHub

/// A repository's pull requests in one state, plus the one opened from the checked-out branch.
@MainActor
@Observable
public final class GitHubPullRequestListModel {
    public private(set) var pullRequests: [GitHubPullRequestSummary] = []
    public private(set) var isLoading = false
    public private(set) var error: String?
    public private(set) var currentBranchPR: GitHubPullRequestSummary?
    public private(set) var currentBranchName: String?

    @ObservationIgnored private let root: URL?
    @ObservationIgnored private let git: LocalGitService

    public init(root: URL?, git: LocalGitService) {
        self.root = root
        self.git = git
    }

    public func load(
        identity: GitHubRepositoryIdentity,
        state: String,
        token tokenProvider: @MainActor () async throws -> String
    ) async {
        isLoading = true
        error = nil
        defer { isLoading = false }
        do {
            let token = try await tokenProvider()
            pullRequests = try await GitHubPRAPI.listPullRequests(
                owner: identity.owner,
                repository: identity.repository,
                state: state,
                token: token
            )
            await resolveCurrentBranch(identity: identity, token: token)
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    private func resolveCurrentBranch(identity: GitHubRepositoryIdentity, token: String) async {
        guard let root else { return }
        guard let branch = (try? await git.status(workspace: root))?.branch else {
            currentBranchName = nil
            currentBranchPR = nil
            return
        }
        currentBranchName = branch
        currentBranchPR = try? await GitHubPRAPI.listPullRequests(
            owner: identity.owner,
            repository: identity.repository,
            state: "open",
            head: "\(identity.owner):\(branch)",
            token: token
        ).first
    }
}

extension GitHubPullRequestListModel {
    /// A new pull request needs a GitHub repository to open it in and a signed-in account.
    public func canCompose(identity: GitHubRepositoryIdentity?, isConnected: Bool) -> Bool {
        identity != nil && isConnected
    }

    public var showsEmptyState: Bool { pullRequests.isEmpty && !isLoading }
}
#endif
