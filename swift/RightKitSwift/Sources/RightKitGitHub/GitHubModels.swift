// GitHub REST response models.
import Foundation

#if os(iOS) || os(macOS)
public struct GitHubPullRequestSummary: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let number: Int
    public let title: String
    public let state: String
    public let draft: Bool
    public let htmlURL: URL
    public let user: GitHubPRUser?
    public let head: GitHubPRRef
    public let base: GitHubPRRef
    public let updatedAt: Date?

    enum CodingKeys: String, CodingKey {
        case id, number, title, state, draft, user, head, base
        case htmlURL = "html_url"
        case updatedAt = "updated_at"
    }
}

public struct GitHubPRUser: Codable, Equatable, Sendable {
    public let login: String
}

public struct GitHubPRRef: Codable, Equatable, Sendable {
    public let ref_: String
    public let sha: String

    enum CodingKeys: String, CodingKey {
        case ref_ = "ref"
        case sha
    }
}

public struct GitHubPullRequestDetail: Codable, Equatable, Sendable {
    public let id: Int64
    public let number: Int
    public let title: String
    public let body: String?
    public let state: String
    public let draft: Bool
    public let merged: Bool
    public let mergeable: Bool?
    public let htmlURL: URL
    public let user: GitHubPRUser?
    public let head: GitHubPRRef
    public let base: GitHubPRRef
    public let additions: Int?
    public let deletions: Int?
    public let changedFiles: Int?
    public let nodeID: String

    enum CodingKeys: String, CodingKey {
        case id, number, title, body, state, draft, merged, mergeable, user, head, base, additions, deletions
        case htmlURL = "html_url"
        case changedFiles = "changed_files"
        case nodeID = "node_id"
    }
}

public struct GitHubPullRequestFile: Codable, Identifiable, Equatable, Sendable {
    public let filename: String
    public let status: String
    public let additions: Int
    public let deletions: Int
    public let patch: String?
    public var id: String { filename }
}

public struct GitHubIssueComment: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let user: GitHubPRUser?
    public let body: String
    public let createdAt: Date?

    enum CodingKeys: String, CodingKey {
        case id, user, body
        case createdAt = "created_at"
    }
}

public struct GitHubCommitStatus: Codable, Equatable, Sendable {
    public let context: String
    public let state: String
    public let description: String?
}

public struct GitHubCombinedStatus: Codable, Equatable, Sendable {
    public let state: String
    public let statuses: [GitHubCommitStatus]
}

public struct GitHubIgnoredValue: Decodable, Equatable, Sendable {
    public init(from decoder: Decoder) throws {}
}

public struct GitHubIssue: Decodable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let number: Int
    public let title: String
    public let state: String
    public let htmlURL: URL?
    let pullRequest: GitHubIgnoredValue?

    enum CodingKeys: String, CodingKey {
        case id, number, title, state
        case htmlURL = "html_url"
        case pullRequest = "pull_request"
    }
}

public struct GitHubRelease: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let tagName: String
    public let name: String?
    public let draft: Bool
    public let prerelease: Bool

    enum CodingKeys: String, CodingKey {
        case id, name, draft, prerelease
        case tagName = "tag_name"
    }
}

public struct GitHubCheckRunsResponse: Codable, Equatable, Sendable {
    public let checkRuns: [GitHubCheckRun]
    enum CodingKeys: String, CodingKey { case checkRuns = "check_runs" }
}

public struct GitHubCheckRun: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let name: String
    public let status: String
    public let conclusion: String?
}

public struct GitHubRepositoryIdentity: Equatable, Sendable {
    public let owner: String
    public let repository: String

    public static func parse(remoteURL: String) -> GitHubRepositoryIdentity? {
        guard let url = URL(string: remoteURL),
              url.scheme == "https",
              url.host == "github.com" else { return nil }
        let parts = url.path.split(separator: "/").filter { !$0.isEmpty }
        guard parts.count == 2 else { return nil }
        var repository = String(parts[1])
        if repository.hasSuffix(".git") { repository.removeLast(4) }
        guard !repository.isEmpty else { return nil }
        return GitHubRepositoryIdentity(owner: String(parts[0]), repository: repository)
    }
}

struct GitHubEmptyResponse: Decodable {}
#endif
