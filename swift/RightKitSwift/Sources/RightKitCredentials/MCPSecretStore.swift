// Per-server MCP credentials. The host names the Keychain service.
import Foundation
import Security

public struct MCPSecretStore: Sendable {
    public enum Failure: Error, LocalizedError, Equatable {
        case keychain(OSStatus)

        public var errorDescription: String? {
            switch self {
            case let .keychain(status):
                return "Keychain error \(status)."
            }
        }
    }

    public enum CredentialKind: String, Sendable, Codable {
        case bearer = "bearer"
        case apiKey = "api_key"
    }

    private struct Record: Codable {
        let kind: CredentialKind
        let value: String
    }

    private let keychain: SecretsStore?

    public init(service: String) {
        keychain = try? SecretsStore(namespace: service, accessibility: .whenUnlockedThisDeviceOnly)
    }

    private func backing() throws -> SecretsStore {
        guard let keychain else { throw Failure.keychain(errSecParam) }
        return keychain
    }

    private static func map(_ error: Error) -> Error {
        guard let error = error as? SecretsError else { return error }
        switch error {
        case let .keychain(status): return Failure.keychain(status)
        case .invalid: return Failure.keychain(errSecParam)
        case .guarded: return Failure.keychain(errSecNotAvailable)
        }
    }

    private func record(serverId: String) throws -> Record? {
        let data: Data?
        do {
            data = try backing().get(account(serverId: serverId))
        } catch {
            throw Self.map(error)
        }
        guard let data else { return nil }
        guard let record = try? JSONDecoder().decode(Record.self, from: data) else {
            throw Failure.keychain(errSecDecode)
        }
        return record
    }

    public func store(_ credential: String, kind: CredentialKind, serverId: String) throws {
        do {
            let data = try JSONEncoder().encode(Record(kind: kind, value: credential))
            try backing().set(account(serverId: serverId), data)
        } catch {
            throw Self.map(error)
        }
    }

    public func read(serverId: String) throws -> String? {
        try record(serverId: serverId)?.value
    }

    public func credentialKind(serverId: String) -> CredentialKind? {
        (try? record(serverId: serverId))?.kind
    }

    public func hasCredential(serverId: String) -> Bool {
        (try? backing().exists(account(serverId: serverId))) ?? false
    }

    public func remove(serverId: String) throws {
        do {
            try backing().delete(account(serverId: serverId))
        } catch {
            throw Self.map(error)
        }
    }

    private func account(serverId: String) -> String {
        "mcp-server:\(serverId)"
    }
}
