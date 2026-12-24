// GitHub pull request, issue, release and check REST calls.
#if os(iOS) || os(macOS)
import Foundation

public enum GitHubPRAPI {
    public struct Failure: LocalizedError {
        public let message: String
        public var errorDescription: String? { message }
        public init(message: String) { self.message = message }
    }

    public static func listPullRequests(
        owner: String,
        repository: String,
        state: String = "open",
        head: String? = nil,
        token: String
    ) async throws -> [GitHubPullRequestSummary] {
        var path = "/repos/\(owner)/\(repository)/pulls?state=\(state)&per_page=50&sort=updated&direction=desc"
        if let head {
            let encoded = head.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? head
            path += "&head=\(encoded)"
        }
        return try await request(path: path, token: token)
    }

    public static func listFiles(
        owner: String,
        repository: String,
        number: Int,
        token: String
    ) async throws -> [GitHubPullRequestFile] {
        try await request(path: "/repos/\(owner)/\(repository)/pulls/\(number)/files?per_page=100", token: token)
    }

    public static func listIssueComments(
        owner: String,
        repository: String,
        number: Int,
        token: String
    ) async throws -> [GitHubIssueComment] {
        try await request(path: "/repos/\(owner)/\(repository)/issues/\(number)/comments?per_page=50", token: token)
    }

    public static func addIssueComment(
        owner: String,
        repository: String,
        number: Int,
        body: String,
        token: String
    ) async throws {
        let _: GitHubEmptyResponse = try await request(
            path: "/repos/\(owner)/\(repository)/issues/\(number)/comments",
            token: token,
            method: "POST",
            body: ["body": body],
            allowEmptyBody: true
        )
    }

    public static func combinedStatus(
        owner: String,
        repository: String,
        ref: String,
        token: String
    ) async throws -> GitHubCombinedStatus {
        try await request(path: "/repos/\(owner)/\(repository)/commits/\(ref)/status", token: token)
    }

    public static func listIssues(
        owner: String,
        repository: String,
        state: String = "open",
        token: String
    ) async throws -> [GitHubIssue] {
        let all: [GitHubIssue] = try await request(
            path: "/repos/\(owner)/\(repository)/issues?state=open&per_page=30",
            token: token
        )
        return all.filter { $0.pullRequest == nil }
    }

    public static func listReleases(
        owner: String,
        repository: String,
        token: String
    ) async throws -> [GitHubRelease] {
        try await request(path: "/repos/\(owner)/\(repository)/releases?per_page=20", token: token)
    }

    public static func getPullRequest(
        owner: String,
        repository: String,
        number: Int,
        token: String
    ) async throws -> GitHubPullRequestDetail {
        try await request(path: "/repos/\(owner)/\(repository)/pulls/\(number)", token: token)
    }

    public static func getDiff(owner: String, repository: String, number: Int, token: String) async throws -> String {
        guard let url = URL(string: GitHubEndpoints.apiBase + "/repos/\(owner)/\(repository)/pulls/\(number)") else {
            throw Failure(message: "Invalid GitHub request.")
        }
        var urlRequest = URLRequest(url: url)
        urlRequest.cachePolicy = .reloadIgnoringLocalCacheData
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/vnd.github.v3.diff", forHTTPHeaderField: "Accept")
        urlRequest.setValue("2022-11-28", forHTTPHeaderField: "X-GitHub-Api-Version")
        let (data, response) = try await URLSession.shared.data(for: urlRequest)
        try Self.assertSuccess(response)
        return String(data: data, encoding: .utf8) ?? ""
    }

    public static func getCheckRuns(owner: String, repository: String, ref: String, token: String) async throws -> [GitHubCheckRun] {
        let response: GitHubCheckRunsResponse = try await request(
            path: "/repos/\(owner)/\(repository)/commits/\(ref)/check-runs",
            token: token
        )
        return response.checkRuns
    }

    public static func updatePullRequest(
        owner: String,
        repository: String,
        number: Int,
        update: PullRequestUpdate,
        token: String
    ) async throws -> GitHubPullRequestDetail {
        var patch: [String: String] = [:]
        if let title = update.title { patch["title"] = title }
        if let body = update.body { patch["body"] = body }
        if let base = update.base { patch["base"] = base }
        if let state = update.state { patch["state"] = state }
        return try await request(
            path: "/repos/\(owner)/\(repository)/pulls/\(number)",
            token: token,
            method: "PATCH",
            body: patch
        )
    }

    public static func markReadyForReview(nodeID: String, token: String) async throws {
        try await graphQL(
            query: "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{isDraft}}}",
            nodeID: nodeID,
            token: token
        )
    }

    public static func convertToDraft(nodeID: String, token: String) async throws {
        try await graphQL(
            query: "mutation($id:ID!){convertPullRequestToDraft(input:{pullRequestId:$id}){pullRequest{isDraft}}}",
            nodeID: nodeID,
            token: token
        )
    }

    private static func graphQL(query: String, nodeID: String, token: String) async throws {
        guard let url = URL(string: GitHubEndpoints.apiBase + "/graphql") else {
            throw Failure(message: "Invalid GitHub request.")
        }
        var urlRequest = URLRequest(url: url)
        urlRequest.httpMethod = "POST"
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/json", forHTTPHeaderField: "Content-Type")
        urlRequest.httpBody = try JSONSerialization.data(withJSONObject: [
            "query": query,
            "variables": ["id": nodeID]
        ] as [String: Any])
        let (data, response) = try await URLSession.shared.data(for: urlRequest)
        try Self.assertSuccess(response)
        if let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let errors = object["errors"] as? [[String: Any]], !errors.isEmpty {
            let message = errors.first?["message"] as? String ?? "GitHub rejected the request."
            throw Failure(message: message)
        }
    }

    public static func submitReview(
        owner: String,
        repository: String,
        number: Int,
        review: PullRequestReview,
        token: String
    ) async throws {
        let _: GitHubEmptyResponse = try await request(
            path: "/repos/\(owner)/\(repository)/pulls/\(number)/reviews",
            token: token,
            method: "POST",
            body: ["event": review.event, "body": review.body],
            allowEmptyBody: true
        )
    }

    public static func mergePullRequest(
        owner: String,
        repository: String,
        number: Int,
        mergeMethod: String,
        token: String
    ) async throws {
        let _: GitHubEmptyResponse = try await request(
            path: "/repos/\(owner)/\(repository)/pulls/\(number)/merge",
            token: token,
            method: "PUT",
            body: ["merge_method": mergeMethod],
            allowEmptyBody: true
        )
    }

    private static func request<T: Decodable>(
        path: String,
        token: String,
        method: String = "GET",
        body: [String: String]? = nil,
        allowEmptyBody: Bool = false
    ) async throws -> T {
        guard let url = URL(string: GitHubEndpoints.apiBase + path) else {
            throw Failure(message: "Invalid GitHub request.")
        }
        var urlRequest = URLRequest(url: url)
        // A cached GET can show a merged pull request as still open.
        urlRequest.cachePolicy = .reloadIgnoringLocalCacheData
        urlRequest.httpMethod = method
        urlRequest.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        urlRequest.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        urlRequest.setValue("2022-11-28", forHTTPHeaderField: "X-GitHub-Api-Version")
        if let body {
            urlRequest.setValue("application/json", forHTTPHeaderField: "Content-Type")
            var payload: [String: Any] = [:]
            for (key, value) in body {
                if value == "true" || value == "false", key == "draft" {
                    payload[key] = (value == "true")
                } else {
                    payload[key] = value
                }
            }
            urlRequest.httpBody = try JSONSerialization.data(withJSONObject: payload)
        }
        let (data, response) = try await URLSession.shared.data(for: urlRequest)
        try Self.assertSuccess(response)
        if allowEmptyBody, data.isEmpty, let empty = GitHubEmptyResponse() as? T {
            return empty
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try decoder.decode(T.self, from: data)
    }

    private static func assertSuccess(_ response: URLResponse) throws {
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            let status = (response as? HTTPURLResponse)?.statusCode ?? -1
            if status == 403 {
                throw Failure(message: "GitHub refused this action: the token lacks the required permission.")
            }
            if status == 422 {
                throw Failure(message: "GitHub rejected the request (HTTP 422).")
            }
            throw Failure(message: "GitHub returned HTTP \(status).")
        }
    }
}

public struct PullRequestUpdate {
    public let title: String?
    public let body: String?
    public let base: String?
    public let state: String?

    public init(title: String?, body: String?, base: String?, state: String?) {
        self.title = title
        self.body = body
        self.base = base
        self.state = state
    }
}

public struct PullRequestReview {
    public let event: String
    public let body: String

    public init(event: String, body: String) {
        self.event = event
        self.body = body
    }
}

public struct PullRequestDraft {
    public let title: String
    public let head: String
    public let base: String
    public let body: String
    public let isDraft: Bool

    public init(title: String, head: String, base: String, body: String, isDraft: Bool) {
        self.title = title
        self.head = head
        self.base = base
        self.body = body
        self.isDraft = isDraft
    }
}

extension GitHubPRAPI {
    public static func createPullRequest(
        owner: String,
        repository: String,
        draft: PullRequestDraft,
        token: String
    ) async throws -> GitHubPullRequestDetail {
        try await request(
            path: "/repos/\(owner)/\(repository)/pulls",
            token: token,
            method: "POST",
            body: [
                "title": draft.title,
                "head": draft.head,
                "base": draft.base,
                "body": draft.body,
                "draft": draft.isDraft ? "true" : "false"
            ]
        )
    }
}
#endif
