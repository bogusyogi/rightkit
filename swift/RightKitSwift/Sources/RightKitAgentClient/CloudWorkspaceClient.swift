#if !os(watchOS)
import Foundation

public struct CloudRepository: Codable, Sendable, Equatable, Identifiable {
    public let providerId: Int
    public let fullName: String
    public let isPrivate: Bool
    public let defaultBranch: String
    public let installationId: Int

    public var id: Int { providerId }

    enum CodingKeys: String, CodingKey {
        case providerId, fullName, defaultBranch, installationId
        case isPrivate = "private"
    }
}

public struct CloudWorkspace: Codable, Sendable, Equatable, Identifiable {
    public let id: String
    public let provider: String
    public let repositoryId: Int
    public let installationId: Int
    public let fullName: String
    public let ref: String
    public let state: String
    public let checkoutPath: String?
    public let resolvedCommit: String?
    public let branch: String?
    public let ownerSessionId: String?
    public let error: String?
    public let createdAt: String
    public let updatedAt: String
}

public struct CloudWorkspaceEvent: Codable, Sendable, Equatable {
    public let seq: Int
    public let at: String
    public let state: String
    public let message: String
}

public struct CloudForgeState: Codable, Sendable, Equatable, Identifiable {
    public let id: String
    public let state: String
    public let login: String?
    public let lastError: String?
}

public enum CloudWorkspaceError: Error, Equatable, Sendable {
    case http(Int, String)
    case githubNotConnectedOnCloud
    case transport(String)
    case decoding(String)
}

public struct CloudWorkspaceClient: Sendable {
    let config: DaemonConfig

    public init(config: DaemonConfig) {
        self.config = config
    }

    private static let requestTimeout: TimeInterval = 10

    public func forgeState() async throws -> [CloudForgeState] {
        struct Wrapper: Decodable { let forges: [CloudForgeState] }
        return try await decoded(Wrapper.self, path: "/forges", method: "GET").forges
    }

    public func repositories() async throws -> [CloudRepository] {
        struct Wrapper: Decodable { let repositories: [CloudRepository] }
        do {
            return try await decoded(Wrapper.self, path: "/forges/github/repositories", method: "GET").repositories
        } catch CloudWorkspaceError.http(409, let message)
            where message.contains("github_not_connected") || message.contains("Connect GitHub") {
            throw CloudWorkspaceError.githubNotConnectedOnCloud
        }
    }

    public func workspaces() async throws -> [CloudWorkspace] {
        struct Wrapper: Decodable { let workspaces: [CloudWorkspace] }
        return try await decoded(Wrapper.self, path: "/cloud-workspaces", method: "GET").workspaces
    }

    public func workspace(_ id: String) async throws -> CloudWorkspace {
        try await decoded(CloudWorkspace.self, path: "/cloud-workspaces/\(encoded(id))", method: "GET")
    }

    public func create(repository: CloudRepository, ref: String?) async throws -> CloudWorkspace {
        struct Body: Encodable {
            let provider: String
            let repositoryId: Int
            let installationId: Int
            let ref: String?
        }
        let body = Body(
            provider: "github",
            repositoryId: repository.providerId,
            installationId: repository.installationId,
            ref: ref
        )
        return try await decoded(
            CloudWorkspace.self, path: "/cloud-workspaces", method: "POST", body: try encode(body)
        )
    }

    public func events(_ id: String, after seq: Int) async throws -> [CloudWorkspaceEvent] {
        struct Wrapper: Decodable { let events: [CloudWorkspaceEvent] }
        let path = "/cloud-workspaces/\(encoded(id))/events?after=\(seq)"
        return try await decoded(Wrapper.self, path: path, method: "GET").events
    }

    public func delete(_ id: String) async throws {
        _ = try await perform(path: "/cloud-workspaces/\(encoded(id))", method: "DELETE", body: nil)
    }

    public func startSession(_ id: String, title: String?) async throws -> String {
        struct Body: Encodable { let title: String? }
        struct Created: Decodable { let id: String }
        let created = try await decoded(
            Created.self,
            path: "/cloud-workspaces/\(encoded(id))/sessions",
            method: "POST",
            body: try encode(Body(title: title))
        )
        return created.id
    }

    public func provisionOrResume(_ repo: CloudRepository, ref: String?) async throws -> CloudWorkspace {
        let wantedRef = ref ?? repo.defaultBranch
        let existing = try await workspaces().first {
            $0.repositoryId == repo.providerId
                && $0.ref == wantedRef
                && !["deleted", "deleting", "failed"].contains($0.state)
        }
        if let existing { return existing }
        return try await create(repository: repo, ref: ref)
    }

    private func encoded(_ id: String) -> String {
        id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? id
    }

    private func encode<T: Encodable>(_ value: T) throws -> Data {
        do {
            return try JSONEncoder().encode(value)
        } catch {
            throw CloudWorkspaceError.transport("encode failed: \(error.localizedDescription)")
        }
    }

    private func makeRequest(path: String, method: String, body: Data?) throws -> URLRequest {
        guard let url = URL(string: config.base + path) else {
            throw CloudWorkspaceError.transport("invalid URL for path \(path)")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = Self.requestTimeout
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func perform(path: String, method: String, body: Data?) async throws -> Data {
        let request = try makeRequest(path: path, method: method, body: body)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await URLSession.shared.data(for: request)
        } catch {
            throw CloudWorkspaceError.transport(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw CloudWorkspaceError.transport("non-HTTP response")
        }
        guard (200..<300).contains(http.statusCode) else {
            throw CloudWorkspaceError.http(http.statusCode, Self.errorMessage(from: data))
        }
        return data
    }

    private func decoded<T: Decodable>(
        _ type: T.Type, path: String, method: String, body: Data? = nil
    ) async throws -> T {
        let data = try await perform(path: path, method: method, body: body)
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw CloudWorkspaceError.decoding(error.localizedDescription)
        }
    }

    private static func errorMessage(from data: Data) -> String {
        struct Body: Decodable { let error: String?; let message: String? }
        if let body = try? JSONDecoder().decode(Body.self, from: data), let text = body.error ?? body.message {
            return text
        }
        return String(data: data.prefix(512), encoding: .utf8) ?? ""
    }
}
#endif
