#if os(iOS) || os(macOS)
import Foundation
import Observation

/// The verdict of a review, by GitHub's own names.
public enum GitHubReviewEvent: String, Sendable {
    case approve = "APPROVE"
    case requestChanges = "REQUEST_CHANGES"
    case comment = "COMMENT"
}

public enum GitHubMergeMethod: String, CaseIterable, Sendable {
    case merge, squash, rebase
}

extension GitHubPullRequestDetail {
    public enum Stage: Equatable, Sendable {
        case draft, merged
        /// GitHub's own state, `open` or `closed`.
        case other(String)
    }

    public var stage: Stage { draft ? .draft : merged ? .merged : .other(state) }

    /// A merged pull request takes no more reviews, edits or merges.
    public var acceptsChanges: Bool { !merged }

    public var canMarkReady: Bool { draft && acceptsChanges }

    public var canConvertToDraft: Bool { !draft && acceptsChanges }

    /// False for a draft, or when GitHub has said it cannot merge. Unknown mergeability is allowed.
    public var allowsMerge: Bool { !draft && mergeable != false }
}

extension GitHubCheckRun {
    public enum Verdict: Sendable {
        case passed, failed, running, unknown
    }

    public var verdict: Verdict {
        switch conclusion {
        case "success": return .passed
        case "failure", "timed_out", "cancelled": return .failed
        default: return status == "completed" ? .unknown : .running
        }
    }

    /// GitHub's word for the run: how it concluded, else where it stands.
    public var outcome: String { conclusion ?? status }
}

/// One pull request with its diff, checks, files and comments, and the actions taken on it.
/// The host supplies the token and every result sentence.
@MainActor
@Observable
public final class GitHubPullRequestDetailModel {
    public typealias TokenProvider = @MainActor () async throws -> String

    public let identity: GitHubRepositoryIdentity
    public let number: Int
    public private(set) var detail: GitHubPullRequestDetail?
    public private(set) var diff = ""
    public private(set) var checks: [GitHubCheckRun] = []
    public private(set) var files: [GitHubPullRequestFile] = []
    public private(set) var comments: [GitHubIssueComment] = []
    public private(set) var combinedStatus: GitHubCombinedStatus?
    public private(set) var actionResult: String?
    public private(set) var isLoading = false
    public private(set) var isActing = false
    public private(set) var error: String?
    public var newComment = ""
    public var reviewComment = ""
    public var mergeMethod = GitHubMergeMethod.merge

    public var canPostComment: Bool { !newComment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    public var canComment: Bool { !reviewComment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    public init(identity: GitHubRepositoryIdentity, number: Int) {
        self.identity = identity
        self.number = number
    }

    public func load(token tokenProvider: TokenProvider) async {
        isLoading = true
        error = nil
        defer { isLoading = false }
        do {
            let token = try await tokenProvider()
            let pullRequest = try await GitHubPRAPI.getPullRequest(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                token: token
            )
            detail = pullRequest
            async let diffTask = GitHubPRAPI.getDiff(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                token: token
            )
            async let checksTask = GitHubPRAPI.getCheckRuns(
                owner: identity.owner,
                repository: identity.repository,
                ref: pullRequest.head.sha,
                token: token
            )
            async let filesTask = GitHubPRAPI.listFiles(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                token: token
            )
            async let commentsTask = GitHubPRAPI.listIssueComments(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                token: token
            )
            async let statusTask = GitHubPRAPI.combinedStatus(
                owner: identity.owner,
                repository: identity.repository,
                ref: pullRequest.head.sha,
                token: token
            )
            diff = (try? await diffTask) ?? ""
            checks = (try? await checksTask) ?? []
            files = (try? await filesTask) ?? []
            comments = (try? await commentsTask) ?? []
            combinedStatus = try? await statusTask
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    public func postComment(token tokenProvider: TokenProvider) async {
        isActing = true
        error = nil
        defer { isActing = false }
        do {
            let token = try await tokenProvider()
            try await GitHubPRAPI.addIssueComment(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                body: newComment,
                token: token
            )
            newComment = ""
            comments = try await GitHubPRAPI.listIssueComments(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                token: token
            )
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    public func review(event: GitHubReviewEvent, result: String, token tokenProvider: TokenProvider) async {
        await perform(result: result, token: tokenProvider) {
            let token = try await tokenProvider()
            try await GitHubPRAPI.submitReview(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                review: PullRequestReview(event: event.rawValue, body: reviewComment),
                token: token
            )
            reviewComment = ""
        }
    }

    public func markReady(result: String, token tokenProvider: TokenProvider) async {
        await perform(result: result, token: tokenProvider) {
            guard let nodeID = detail?.nodeID else { return }
            let token = try await tokenProvider()
            try await GitHubPRAPI.markReadyForReview(nodeID: nodeID, token: token)
        }
    }

    public func convertToDraft(result: String, token tokenProvider: TokenProvider) async {
        await perform(result: result, token: tokenProvider) {
            guard let nodeID = detail?.nodeID else { return }
            let token = try await tokenProvider()
            try await GitHubPRAPI.convertToDraft(nodeID: nodeID, token: token)
        }
    }

    public func merge(result: String, token tokenProvider: TokenProvider) async {
        await perform(result: result, token: tokenProvider) {
            let token = try await tokenProvider()
            try await GitHubPRAPI.mergePullRequest(
                owner: identity.owner,
                repository: identity.repository,
                number: number,
                mergeMethod: mergeMethod.rawValue,
                token: token
            )
        }
    }

    private func perform(result: String, token tokenProvider: TokenProvider, _ action: @MainActor () async throws -> Void) async {
        isActing = true
        error = nil
        actionResult = nil
        defer { isActing = false }
        do {
            try await action()
            await load(token: tokenProvider)
            actionResult = result
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }
}

extension GitHubPullRequestDetailModel {
    public var isBusy: Bool { isActing || isLoading }
}
#endif
