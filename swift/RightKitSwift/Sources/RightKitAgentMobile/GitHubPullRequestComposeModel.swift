#if !os(watchOS)
import Foundation
import Observation
import RightKitGitHub

/// Creating or editing one pull request: prefill, branch publish, reuse of an open one and save.
@MainActor
@Observable
public final class GitHubPullRequestComposeModel {
    public enum Mode {
        case create
        case update(GitHubPullRequestDetail)
    }

    public struct Messages: Sendable {
        public var headRequired: String
        public var reused: @Sendable (_ number: Int, _ head: String) -> String

        public init(headRequired: String, reused: @escaping @Sendable (_ number: Int, _ head: String) -> String) {
            self.headRequired = headRequired
            self.reused = reused
        }
    }

    private struct Failure: LocalizedError {
        let value: String
        var errorDescription: String? { value }
    }

    public var title = ""
    public var descriptionText = ""
    public var base: String
    public var head = ""
    public var draft = false
    public private(set) var isSaving = false
    public private(set) var isPublishing = false
    public private(set) var error: String?
    public private(set) var reusedMessage: String?

    public let mode: Mode
    @ObservationIgnored private let identity: GitHubRepositoryIdentity
    @ObservationIgnored private let root: URL?
    @ObservationIgnored private let git: LocalGitService
    @ObservationIgnored private let messages: Messages
    @ObservationIgnored private let defaultBase: String

    public init(
        identity: GitHubRepositoryIdentity,
        root: URL?,
        mode: Mode,
        git: LocalGitService,
        messages: Messages,
        defaultBase: String = "main"
    ) {
        self.identity = identity
        self.root = root
        self.mode = mode
        self.git = git
        self.messages = messages
        self.defaultBase = defaultBase
        base = defaultBase
    }

    public var isCreate: Bool {
        if case .create = mode { return true }
        return false
    }

    public var canSave: Bool {
        !isSaving && !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func prefill() async {
        switch mode {
        case .create:
            base = defaultBase
            if let root {
                if let status = try? await git.status(workspace: root) {
                    head = status.branch ?? ""
                }
            }
        case .update(let detail):
            title = detail.title
            descriptionText = detail.body ?? ""
            base = detail.base.ref_
        }
    }

    /// True when the sheet is done. `onSaved` gets the number of an already-open pull request that was reused.
    public func save(
        token tokenProvider: @MainActor () async throws -> String,
        onSaved: (Int?) -> Void
    ) async -> Bool {
        isSaving = true
        error = nil
        reusedMessage = nil
        defer {
            isSaving = false
            isPublishing = false
        }
        do {
            let token = try await tokenProvider()
            switch mode {
            case .create:
                guard try await createPullRequest(token: token, onSaved: onSaved) else { return false }
            case .update(let detail):
                _ = try await GitHubPRAPI.updatePullRequest(
                    owner: identity.owner,
                    repository: identity.repository,
                    number: detail.number,
                    update: PullRequestUpdate(title: title, body: descriptionText, base: base, state: nil),
                    token: token
                )
            }
            onSaved(nil)
            return true
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return false
        }
    }

    private func createPullRequest(token: String, onSaved: (Int?) -> Void) async throws -> Bool {
        let trimmedHead = head.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedHead.isEmpty else {
            throw Failure(value: messages.headRequired)
        }
        if let root {
            isPublishing = true
            try await git.push(workspace: root, token: token)
            isPublishing = false
        }
        let existing = try await GitHubPRAPI.listPullRequests(
            owner: identity.owner,
            repository: identity.repository,
            state: "open",
            head: "\(identity.owner):\(trimmedHead)",
            token: token
        )
        if let reused = existing.first {
            reusedMessage = messages.reused(reused.number, trimmedHead)
            onSaved(reused.number)
            return false
        }
        _ = try await GitHubPRAPI.createPullRequest(
            owner: identity.owner,
            repository: identity.repository,
            draft: PullRequestDraft(
                title: title,
                head: trimmedHead,
                base: base,
                body: descriptionText,
                isDraft: draft
            ),
            token: token
        )
        return true
    }
}
#endif
