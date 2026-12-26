#if !os(watchOS)
import Foundation

public struct DaemonCloudClient: DaemonCloudClienting {
    private static let timeout: TimeInterval = 30
    private static let maxErrorBodyBytes = 4096

    private let config: DaemonConfig
    private let session: URLSession

    public init(config: DaemonConfig, session: URLSession = URLSession(configuration: .default)) {
        self.config = config
        self.session = session
    }

    public func forges() async throws -> [DaemonForgeConnection] {
        struct Wrapper: Decodable { let forges: [DaemonForgeConnection] }
        return try await decoded(Wrapper.self, path: "/forges", method: "GET").forges
    }

    public func connectGitHub() async throws -> DaemonForgeConnectStart {
        try await decoded(
            DaemonForgeConnectStart.self,
            path: "/forges/github/connect",
            method: "POST",
            body: Data("{}".utf8)
        )
    }

    public func disconnectGitHub() async throws {
        _ = try await perform(path: "/forges/github/connect", method: "DELETE")
    }

    public func installations() async throws -> [DaemonForgeInstallation] {
        struct Wrapper: Decodable { let installations: [DaemonForgeInstallation] }
        return try await decoded(Wrapper.self, path: "/forges/github/installations", method: "GET").installations
    }

    public func repositories(installationId: Int?) async throws -> [DaemonForgeRepository] {
        struct Wrapper: Decodable { let repositories: [DaemonForgeRepository] }
        let query = installationId.map { [URLQueryItem(name: "installationId", value: String($0))] }
        return try await decoded(
            Wrapper.self,
            path: "/forges/github/repositories",
            method: "GET",
            query: query
        ).repositories
    }

    public func createWorkspace(_ request: DaemonCloudWorkspaceRequest) async throws -> DaemonCloudWorkspace {
        let body: Data
        do {
            body = try JSONEncoder().encode(request)
        } catch {
            throw DaemonError.transport("encode failed: \(error.localizedDescription)")
        }
        return try await decoded(DaemonCloudWorkspace.self, path: "/cloud-workspaces", method: "POST", body: body)
    }

    public func workspaces() async throws -> [DaemonCloudWorkspace] {
        struct Wrapper: Decodable { let workspaces: [DaemonCloudWorkspace] }
        return try await decoded(Wrapper.self, path: "/cloud-workspaces", method: "GET").workspaces
    }

    public func workspace(id: String) async throws -> DaemonCloudWorkspace {
        try await decoded(DaemonCloudWorkspace.self, path: "/cloud-workspaces/\(encoded(id))", method: "GET")
    }

    public func deleteWorkspace(id: String) async throws {
        _ = try await perform(path: "/cloud-workspaces/\(encoded(id))", method: "DELETE")
    }

    public func workspaceEvents(id: String, after seq: Int) async throws -> [DaemonCloudWorkspaceEvent] {
        struct Wrapper: Decodable { let events: [DaemonCloudWorkspaceEvent] }
        return try await decoded(
            Wrapper.self,
            path: "/cloud-workspaces/\(encoded(id))/events",
            method: "GET",
            query: [URLQueryItem(name: "after", value: String(seq))]
        ).events
    }

    public func createSession(workspaceId: String, title: String?) async throws -> DaemonCloudBoundSession {
        let titleValue: Any = title.map { $0 as Any } ?? NSNull()
        let body: Data
        do {
            body = try JSONSerialization.data(withJSONObject: ["title": titleValue])
        } catch {
            throw DaemonError.transport("encode failed: \(error.localizedDescription)")
        }
        return try await decoded(
            DaemonCloudBoundSession.self,
            path: "/cloud-workspaces/\(encoded(workspaceId))/sessions",
            method: "POST",
            body: body
        )
    }

    private func encoded(_ id: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/")
        return id.addingPercentEncoding(withAllowedCharacters: allowed) ?? id
    }

    private func makeRequest(path: String, method: String, query: [URLQueryItem]?, body: Data?) throws -> URLRequest {
        guard var components = URLComponents(string: config.base + path) else {
            throw DaemonError.transport("invalid URL for path \(path)")
        }
        if let query { components.queryItems = query }
        guard let url = components.url else {
            throw DaemonError.transport("invalid URL for path \(path)")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = Self.timeout
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func perform(path: String, method: String, query: [URLQueryItem]? = nil, body: Data? = nil) async throws -> Data {
        let request = try makeRequest(path: path, method: method, query: query, body: body)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch is CancellationError {
            throw DaemonError.cancelled
        } catch {
            throw DaemonError.transport(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw DaemonError.transport("non-HTTP response")
        }
        guard (200..<300).contains(http.statusCode) else {
            let text = String(data: data.prefix(Self.maxErrorBodyBytes), encoding: .utf8) ?? ""
            throw DaemonError.http(status: http.statusCode, body: text)
        }
        return data
    }

    private func decoded<T: Decodable>(
        _ type: T.Type,
        path: String,
        method: String,
        query: [URLQueryItem]? = nil,
        body: Data? = nil
    ) async throws -> T {
        let data = try await perform(path: path, method: method, query: query, body: body)
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw DaemonError.decoding(error.localizedDescription)
        }
    }
}
#endif
