#if os(iOS) || os(macOS)
import Foundation
import Observation

/// A repository's open issues, releases and combined commit status, with issue commenting.
@MainActor
@Observable
public final class GitHubForgeActivityModel {
    public typealias TokenProvider = @MainActor () async throws -> String
    public enum Listing: Sendable {
        case issues, releases
    }

    public let identity: GitHubRepositoryIdentity
    public private(set) var issues: [GitHubIssue] = []
    public private(set) var releases: [GitHubRelease] = []
    public private(set) var combined: GitHubCombinedStatus?
    public private(set) var isLoading = false
    public private(set) var error: String?

    public init(identity: GitHubRepositoryIdentity) {
        self.identity = identity
    }

    private func describe(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }

    public func clearError() {
        error = nil
    }

    public func load(_ listing: Listing, token tokenProvider: TokenProvider) async {
        error = nil
        isLoading = true
        defer { isLoading = false }
        do {
            let token = try await tokenProvider()
            switch listing {
            case .issues:
                issues = try await GitHubPRAPI.listIssues(
                    owner: identity.owner, repository: identity.repository, state: "open", token: token)
            case .releases:
                releases = try await GitHubPRAPI.listReleases(
                    owner: identity.owner, repository: identity.repository, token: token)
            }
        } catch {
            self.error = describe(error)
        }
    }

    public func loadStatus(ref: String, defaultRef: String = "main", token tokenProvider: TokenProvider) async {
        error = nil
        isLoading = true
        defer { isLoading = false }
        let trimmed = ref.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            let token = try await tokenProvider()
            combined = try await GitHubPRAPI.combinedStatus(
                owner: identity.owner, repository: identity.repository,
                ref: trimmed.isEmpty ? defaultRef : trimmed, token: token)
        } catch {
            combined = nil
            self.error = describe(error)
        }
    }

    public func addComment(_ text: String, to number: Int, token tokenProvider: TokenProvider) async {
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty else { return }
        error = nil
        do {
            let token = try await tokenProvider()
            try await GitHubPRAPI.addIssueComment(
                owner: identity.owner, repository: identity.repository,
                number: number, body: body, token: token)
        } catch {
            self.error = describe(error)
        }
    }
}

extension GitHubForgeActivityModel {
    public var showsNoIssues: Bool { issues.isEmpty && !isLoading && error == nil }
    public var showsNoReleases: Bool { releases.isEmpty && !isLoading && error == nil }
}
#endif
