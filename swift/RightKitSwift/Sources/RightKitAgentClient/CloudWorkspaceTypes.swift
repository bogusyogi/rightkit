#if !os(watchOS)
import Foundation

public enum DaemonForgeState: String, Codable, Sendable {
    case disconnected, pending, connected, unknown

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = DaemonForgeState(rawValue: raw) ?? .unknown
    }
}

public struct DaemonForgePending: Codable, Equatable, Sendable {
    public let userCode: String
    public let verificationUri: String
    public let expiresAt: String
}

public struct DaemonForgeConnection: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let state: DaemonForgeState
    public let login: String?
    public let pending: DaemonForgePending?
    public let lastError: String?
}

public struct DaemonForgeConnectStart: Codable, Equatable, Sendable {
    public let state: String
    public let userCode: String
    public let verificationUri: String
    public let expiresIn: Int
    public let interval: Int
}

public struct DaemonForgeInstallation: Codable, Equatable, Identifiable, Sendable {
    public let id: Int
    public let account: String
    public let repositorySelection: String
}

public struct DaemonForgeRepository: Codable, Equatable, Identifiable, Sendable {
    public let providerId: Int
    public let fullName: String
    public let `private`: Bool
    public let defaultBranch: String
    public let installationId: Int
    public var id: Int { providerId }
}

public struct DaemonCloudWorkspaceRequest: Encodable, Sendable {
    public let provider: String
    public let repositoryId: Int
    public let installationId: Int
    public let ref: String?
    public let shallow: Bool?

    public init(repositoryId: Int, installationId: Int, ref: String?, shallow: Bool?) {
        self.provider = "github"
        self.repositoryId = repositoryId
        self.installationId = installationId
        self.ref = ref
        self.shallow = shallow
    }
}

public enum DaemonCloudWorkspaceState: String, Codable, Sendable {
    case requested, provisioning, ready, active, failed, deleting, deleted, unknown

    public init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = DaemonCloudWorkspaceState(rawValue: raw) ?? .unknown
    }

    public var isSettled: Bool {
        self == .ready || self == .active || self == .failed || self == .deleted
    }
}

public struct DaemonCloudWorkspace: Codable, Equatable, Identifiable, Sendable {
    public let id: String
    public let provider: String
    public let repositoryId: Int
    public let installationId: Int
    public let fullName: String
    public let ref: String
    public let state: DaemonCloudWorkspaceState
    public let checkoutPath: String?
    public let resolvedCommit: String?
    public let branch: String?
    public let ownerSessionId: String?
    public let error: String?
    public let createdAt: String
    public let updatedAt: String
}

public struct DaemonCloudWorkspaceEvent: Codable, Equatable, Identifiable, Sendable {
    public let seq: Int
    public let at: String
    public let state: String
    public let message: String
    public var id: Int { seq }
}

public struct DaemonCloudBoundSession: Decodable, Equatable, Sendable {
    public let id: String
    public let workspaceId: String
}

public enum DaemonCloudError {
    public static func code(from error: Error) -> String? {
        guard case let DaemonError.http(_, body) = error,
              let data = body.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let code = object["error"] as? String
        else { return nil }
        return code
    }
}

public protocol DaemonCloudClienting: Sendable {
    func forges() async throws -> [DaemonForgeConnection]
    func connectGitHub() async throws -> DaemonForgeConnectStart
    func disconnectGitHub() async throws
    func installations() async throws -> [DaemonForgeInstallation]
    func repositories(installationId: Int?) async throws -> [DaemonForgeRepository]
    func createWorkspace(_ request: DaemonCloudWorkspaceRequest) async throws -> DaemonCloudWorkspace
    func workspaces() async throws -> [DaemonCloudWorkspace]
    func workspace(id: String) async throws -> DaemonCloudWorkspace
    func deleteWorkspace(id: String) async throws
    func workspaceEvents(id: String, after seq: Int) async throws -> [DaemonCloudWorkspaceEvent]
    func createSession(workspaceId: String, title: String?) async throws -> DaemonCloudBoundSession
}
#endif
