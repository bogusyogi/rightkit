// GitHub account store. The host names the preference prefix, secret store and OAuth client id.
#if os(iOS) || os(macOS)
import Foundation
import Observation
import RightKitCredentials

public struct GitHubRepository: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let name: String
    public let fullName: String
    public let cloneURL: String
    public let isPrivate: Bool
    public let defaultBranch: String
    public let updatedAt: Date?

    enum CodingKeys: String, CodingKey {
        case id, name
        case fullName = "full_name"
        case cloneURL = "clone_url"
        case isPrivate = "private"
        case defaultBranch = "default_branch"
        case updatedAt = "updated_at"
    }
}

public struct GitHubPullRequest: Codable, Identifiable, Equatable, Sendable {
    public let id: Int64
    public let number: Int
    public let htmlURL: URL
    public let title: String

    enum CodingKeys: String, CodingKey {
        case id, number, title
        case htmlURL = "html_url"
    }
}

public struct GitHubPullRequestDraft: Sendable {
    public let remoteURL: String
    public let head: String
    public let base: String
    public let title: String
    public let body: String
}

@MainActor
@Observable
public final class GitHubAccountStore {
    private var connectedKey: String { defaultsPrefix + "connected" }
    private var loginKey: String { defaultsPrefix + "login" }
    private nonisolated static let secretId = "github.com"

    public private(set) var isConnected: Bool
    public private(set) var login: String?
    public private(set) var repositories: [GitHubRepository] = []
    public private(set) var lastError: String?
    public private(set) var isLoading = false
    public private(set) var needsReconnect = false
    public private(set) var installationCount = 0

    private var refreshTask: Task<GitHubOAuthCredential, Error>?

    private let defaultsPrefix: String
    private let configuredClientID: @Sendable () -> String
    private let defaults: UserDefaults
    private let secrets: SecretStore

    public init(
        defaultsPrefix: String,
        secrets: SecretStore,
        clientID: @escaping @Sendable () -> String,
        defaults: UserDefaults = .standard
    ) {
        self.defaultsPrefix = defaultsPrefix
        self.configuredClientID = clientID
        self.defaults = defaults
        self.secrets = secrets
        isConnected = defaults.bool(forKey: defaultsPrefix + "connected")
        login = defaults.string(forKey: defaultsPrefix + "login")
    }

    /// The stored access token, read without unlocking or refreshing, for work that cannot prompt.
    public nonisolated static func storedAccessToken(secrets: SecretStore) -> String? {
        guard let stored = try? secrets.read(kind: .forgeToken, id: secretId) else { return nil }
        if let data = stored.data(using: .utf8),
           let credential = try? JSONDecoder().decode(GitHubOAuthCredential.self, from: data) {
            return credential.accessToken
        }
        return stored
    }

    /// Loaded repositories whose full name contains `search`; all of them when it is empty.
    public func repositories(matching search: String) -> [GitHubRepository] {
        guard !search.isEmpty else { return repositories }
        return repositories.filter { $0.fullName.localizedCaseInsensitiveContains(search) }
    }

    public func connect(token: String) async throws {
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw GitHubFailure("GitHub token is required.") }
        let user: GitHubUser = try await request(path: "/user", token: trimmed)
        try secrets.store(trimmed, kind: .forgeToken, id: Self.secretId)
        needsReconnect = false
        isConnected = true
        login = user.login
        defaults.set(true, forKey: connectedKey)
        defaults.set(user.login, forKey: loginKey)
        lastError = nil
    }

    public func signInWithGitHub() async throws {
        let credential = try await GitHubOAuth().signIn(clientID: githubClientID)
        let user: GitHubUser = try await request(path: "/user", token: credential.accessToken)
        try store(credential)
        connect(user: user)
    }

    /// Stays connected, with ``lastError`` set, when the token could not be deleted.
    public func disconnect() {
        do {
            try secrets.remove(kind: .forgeToken, id: Self.secretId)
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            return
        }
        lastError = nil
        isConnected = false
        login = nil
        repositories = []
        needsReconnect = false
        defaults.removeObject(forKey: connectedKey)
        defaults.removeObject(forKey: loginKey)
    }

    private func markReconnectRequired() {
        try? secrets.remove(kind: .forgeToken, id: Self.secretId)
        isConnected = false
        defaults.removeObject(forKey: connectedKey)
        repositories = []
        needsReconnect = true
        lastError = GitHubAuthError.reconnectRequired.errorDescription
    }

    public func token(gate: AppLockGate) async throws -> String {
        try await gate.unlockIfNeeded(reason: "Use GitHub to reach your repositories.")
        guard let stored = try secrets.read(kind: .forgeToken, id: Self.secretId) else {
            throw GitHubFailure("GitHub credential is missing. Connect GitHub again.")
        }
        guard let data = stored.data(using: .utf8),
              let credential = try? JSONDecoder().decode(GitHubOAuthCredential.self, from: data) else {
            return stored
        }
        guard let expiresAt = credential.expiresAt,
              expiresAt.timeIntervalSinceNow < 60 else {
            return credential.accessToken
        }
        guard credential.refreshToken != nil,
              (credential.refreshExpiresAt?.timeIntervalSinceNow ?? 1) > 0 else {
            markReconnectRequired()
            throw GitHubAuthError.reconnectRequired
        }
        return try await refreshedCredential(credential).accessToken
    }

    private func refreshedCredential(
        _ credential: GitHubOAuthCredential
    ) async throws -> GitHubOAuthCredential {
        if let refreshTask { return try await refreshTask.value }
        guard let refreshToken = credential.refreshToken else {
            markReconnectRequired()
            throw GitHubAuthError.reconnectRequired
        }
        let clientID = githubClientID
        let task = Task<GitHubOAuthCredential, Error> {
            defer { self.refreshTask = nil }
            do {
                let refreshed = try await GitHubOAuth().refresh(
                    clientID: clientID,
                    refreshToken: refreshToken
                )
                try self.store(refreshed)
                return refreshed
            } catch GitHubAuthError.reconnectRequired {
                self.markReconnectRequired()
                throw GitHubAuthError.reconnectRequired
            }
        }
        refreshTask = task
        return try await task.value
    }

    private func storedOAuthCredential() -> GitHubOAuthCredential? {
        guard let stored = try? secrets.read(kind: .forgeToken, id: Self.secretId),
              let data = stored.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(GitHubOAuthCredential.self, from: data)
    }

    public func loadRepositories(gate: AppLockGate) async {
        isLoading = true
        defer { isLoading = false }
        do {
            let token = try await token(gate: gate)
            let values: [GitHubRepository]
            if storedOAuthCredential() != nil {
                values = try await installationRepositories(token: token)
            } else {
                values = try await request(
                    path:
                        "/user/repos?sort=updated&direction=desc&per_page=100&affiliation=owner,collaborator,organization_member",
                    token: token
                )
                installationCount = 0
            }
            repositories = values
            lastError = nil
        } catch GitHubAuthError.reconnectRequired {
            markReconnectRequired()
        } catch {
            lastError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    private func installationRepositories(token: String) async throws -> [GitHubRepository] {
        let page: InstallationsPage = try await request(
            path: "/user/installations?per_page=100",
            token: token
        )
        installationCount = page.installations.count
        var seen = Set<Int64>()
        var values: [GitHubRepository] = []
        for installation in page.installations {
            for number in 1...10 {
                let result: InstallationRepositories = try await request(
                    path: "/user/installations/\(installation.id)/repositories?per_page=100&page=\(number)",
                    token: token
                )
                for repository in result.repositories where seen.insert(repository.id).inserted {
                    values.append(repository)
                }
                if result.repositories.count < 100 { break }
            }
        }
        return values.sorted {
            ($0.updatedAt ?? .distantPast) > ($1.updatedAt ?? .distantPast)
        }
    }

    public func createPullRequest(
        _ draft: GitHubPullRequestDraft,
        gate: AppLockGate
    ) async throws -> GitHubPullRequest {
        guard let identity = Self.repositoryIdentity(draft.remoteURL) else {
            throw GitHubFailure("Origin is not a supported github.com repository URL.")
        }
        let token = try await token(gate: gate)
        do {
            return try await request(
                path: "/repos/\(identity.owner)/\(identity.repository)/pulls",
                token: token,
                method: "POST",
                body: ["title": draft.title, "head": draft.head, "base": draft.base, "body": draft.body]
            )
        } catch GitHubAuthError.reconnectRequired {
            markReconnectRequired()
            throw GitHubAuthError.reconnectRequired
        }
    }

    private func request<T: Decodable>(
        path: String,
        token: String,
        method: String = "GET",
        body: [String: String]? = nil
    ) async throws -> T {
        guard let url = URL(string: GitHubEndpoints.apiBase + path) else {
            throw GitHubFailure("Invalid GitHub request.")
        }
        var request = URLRequest(url: url)
        // A cached GET can show a pull request as it was a minute ago.
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.httpMethod = method
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("2022-11-28", forHTTPHeaderField: "X-GitHub-Api-Version")
        if let body {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let (data, response) = try await URLSession.shared.data(for: request)
        if (response as? HTTPURLResponse)?.statusCode == 401 {
            throw GitHubAuthError.reconnectRequired
        }
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            let status = (response as? HTTPURLResponse)?.statusCode ?? -1
            throw GitHubFailure("GitHub returned HTTP \(status).")
        }
        return try JSONDecoder.github.decode(T.self, from: data)
    }

    private var githubClientID: String {
        configuredClientID()
    }

    private func store(_ credential: GitHubOAuthCredential) throws {
        let data = try JSONEncoder().encode(credential)
        guard let value = String(data: data, encoding: .utf8) else {
            throw GitHubFailure("Could not store GitHub login.")
        }
        try secrets.store(value, kind: .forgeToken, id: Self.secretId)
    }

    private func connect(user: GitHubUser) {
        isConnected = true
        login = user.login
        defaults.set(true, forKey: connectedKey)
        defaults.set(user.login, forKey: loginKey)
        needsReconnect = false
        lastError = nil
    }

    private static func repositoryIdentity(_ remoteURL: String) -> (owner: String, repository: String)? {
        guard let identity = GitHubRepositoryIdentity.parse(remoteURL: remoteURL) else { return nil }
        return (identity.owner, identity.repository)
    }
}

private struct GitHubUser: Decodable { let login: String }

private struct InstallationsPage: Decodable { let installations: [Installation] }
private struct Installation: Decodable { let id: Int64 }
private struct InstallationRepositories: Decodable { let repositories: [GitHubRepository] }

private struct GitHubFailure: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

private extension JSONDecoder {
    static var github: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
#endif
