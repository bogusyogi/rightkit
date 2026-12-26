#if !os(watchOS)
import Foundation
import Observation
import RightKitCredentials

public struct MCPServerConfig: Identifiable, Codable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var endpoint: String
    public var isEnabled: Bool

    public init(id: String = UUID().uuidString, name: String, endpoint: String, isEnabled: Bool = true) {
        self.id = id
        self.name = name
        self.endpoint = endpoint
        self.isEnabled = isEnabled
    }
}

public struct MCPConnectorMessages: Sendable {
    public var fieldsRequired: String
    public var endpointNotAllowed: String
    public var nameTaken: String
    public var secretUnavailable: @Sendable (_ serverName: String) -> String
    public var unlockReason: String

    public init(
        fieldsRequired: String,
        endpointNotAllowed: String,
        nameTaken: String,
        secretUnavailable: @escaping @Sendable (_ serverName: String) -> String,
        unlockReason: String
    ) {
        self.fieldsRequired = fieldsRequired
        self.endpointNotAllowed = endpointNotAllowed
        self.nameTaken = nameTaken
        self.secretUnavailable = secretUnavailable
        self.unlockReason = unlockReason
    }
}

public struct MCPConnectorFailure: LocalizedError {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

public enum MCPCredentialStatus: Equatable, Sendable {
    /// The connector refers to a session secret by name.
    case sessionSecret(name: String, isSaved: Bool)
    case saved(MCPSecretStore.CredentialKind?)
    case missing
}

@MainActor
@Observable
public final class LocalMCPConnectorStore {
    public private(set) var servers: [MCPServerConfig] = []

    @ObservationIgnored private let configsKey: String
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let secrets: MCPSecretStore
    @ObservationIgnored private let sessionSecrets: SessionSecretsStore
    @ObservationIgnored private let messages: MCPConnectorMessages

    public init(
        configsKey: String,
        secrets: MCPSecretStore,
        sessionSecrets: SessionSecretsStore,
        messages: MCPConnectorMessages,
        defaults: UserDefaults = .standard
    ) {
        self.configsKey = configsKey
        self.secrets = secrets
        self.sessionSecrets = sessionSecrets
        self.messages = messages
        self.defaults = defaults
        servers = Self.loadServers(from: defaults, key: configsKey)
    }

    public func hasCredential(serverId: String) -> Bool {
        secrets.hasCredential(serverId: serverId)
    }

    public func credentialKind(serverId: String) -> MCPSecretStore.CredentialKind? {
        secrets.credentialKind(serverId: serverId)
    }

    private static func referencedKey(_ stored: String) -> String? {
        guard stored.hasPrefix("${"), stored.hasSuffix("}") else { return nil }
        return String(stored.dropFirst(2).dropLast())
    }

    public func requiredSecretName(serverId: String) -> String? {
        guard let stored = try? secrets.read(serverId: serverId),
              let name = Self.referencedKey(stored) else { return nil }
        guard let first = name.unicodeScalars.first,
              first == "_" || ("A"..."Z").contains(first),
              name.unicodeScalars.allSatisfy({ $0 == "_" || ("A"..."Z").contains($0) || ("0"..."9").contains($0) })
        else { return nil }
        return name
    }

    public func hasSessionSecret(_ name: String) -> Bool {
        sessionSecrets.hasValue(forKey: name)
    }

    /// A session secret the connector refers to decides its status before a credential of its own.
    public func credentialStatus(serverId: String) -> MCPCredentialStatus {
        if let name = requiredSecretName(serverId: serverId) {
            return .sessionSecret(name: name, isSaved: hasSessionSecret(name))
        }
        return hasCredential(serverId: serverId) ? .saved(credentialKind(serverId: serverId)) : .missing
    }

    public func addServer(
        name: String,
        endpoint: String,
        credential: String?,
        credentialKind: MCPSecretStore.CredentialKind
    ) throws {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedEndpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty, !trimmedEndpoint.isEmpty else {
            throw MCPConnectorFailure(messages.fieldsRequired)
        }
        guard let url = URLComponents(string: trimmedEndpoint), url.scheme == "https",
              url.host != nil, url.user == nil, url.password == nil else {
            throw MCPConnectorFailure(messages.endpointNotAllowed)
        }
        guard !servers.contains(where: { $0.name.caseInsensitiveCompare(trimmedName) == .orderedSame }) else {
            throw MCPConnectorFailure(messages.nameTaken)
        }
        let config = MCPServerConfig(name: trimmedName, endpoint: trimmedEndpoint)
        if let credential, !credential.isEmpty {
            try secrets.store(credential, kind: credentialKind, serverId: config.id)
        }
        servers.append(config)
        persist()
    }

    public func runtimeConfigurations(gate: AppLockGate) async throws -> [LocalRuntimeMCPConfiguration] {
        var configs: [LocalRuntimeMCPConfiguration] = []
        for server in servers where server.isEnabled {
            if secrets.hasCredential(serverId: server.id) {
                try await gate.unlockIfNeeded(reason: messages.unlockReason)
            }
            var token = try secrets.read(serverId: server.id)
            if let reference = token, let key = Self.referencedKey(reference) {
                guard SessionSecretsStore.isValidKey(key), let value = try sessionSecrets.read(forKey: key) else {
                    throw MCPConnectorFailure(messages.secretUnavailable(server.name))
                }
                token = value
            }
            configs.append(.init(name: server.name, endpoint: server.endpoint, accessToken: token))
        }
        return configs
    }

    public func setEnabled(_ enabled: Bool, serverId: String) {
        guard let index = servers.firstIndex(where: { $0.id == serverId }) else { return }
        servers[index].isEnabled = enabled
        persist()
    }

    /// Keeps the server when its credential could not be deleted.
    public func removeServer(serverId: String) {
        guard (try? secrets.remove(serverId: serverId)) != nil else { return }
        servers.removeAll { $0.id == serverId }
        persist()
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(servers) else { return }
        defaults.set(data, forKey: configsKey)
    }

    private static func loadServers(from defaults: UserDefaults, key: String) -> [MCPServerConfig] {
        guard let data = defaults.data(forKey: key),
              let decoded = try? JSONDecoder().decode([MCPServerConfig].self, from: data)
        else { return [] }
        return decoded
    }
}
#endif
