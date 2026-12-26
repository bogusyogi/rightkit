#if !os(watchOS)
import Foundation

public struct SessionSummary: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public let model: String
    public var workspaceRoot: String?
    public var executionBackend: String?
    public var updatedAt: String?
    public var driverKind: String?
    public var chatState: SessionChatState?

    public init(
        id: String, title: String, model: String,
        workspaceRoot: String? = nil, executionBackend: String? = nil, updatedAt: String? = nil,
        driverKind: String? = nil, chatState: SessionChatState? = nil
    ) {
        self.id = id
        self.title = title
        self.model = model
        self.workspaceRoot = workspaceRoot
        self.executionBackend = executionBackend
        self.updatedAt = updatedAt
        self.driverKind = driverKind
        self.chatState = chatState
    }

    enum CodingKeys: String, CodingKey {
        case id, title, model, workspaceRoot, executionBackend, updatedAt, driverKind, chatState
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = (try? c.decode(String.self, forKey: .title)) ?? id
        model = (try? c.decode(String.self, forKey: .model)) ?? ""
        workspaceRoot = try? c.decodeIfPresent(String.self, forKey: .workspaceRoot)
        executionBackend = try? c.decodeIfPresent(String.self, forKey: .executionBackend)
        updatedAt = try? c.decodeIfPresent(String.self, forKey: .updatedAt)
        driverKind = try? c.decodeIfPresent(String.self, forKey: .driverKind)
        chatState = try? c.decodeIfPresent(SessionChatState.self, forKey: .chatState)
    }
}

public struct SessionChatState: Codable, Equatable, Sendable {
    public let state: String
    public let needsYou: Bool

    public init(state: String, needsYou: Bool) {
        self.state = state
        self.needsYou = needsYou
    }
}

public struct OrchestrationSettings: Decodable, Sendable {
    public let models: [String]
    public let primaryModel: String?

    enum CodingKeys: String, CodingKey {
        case models
        case primaryOrchestratorModelId
    }

    private struct ModelEntry: Decodable { let id: String? }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let entries = (try? c.decode([ModelEntry].self, forKey: .models)) ?? []
        models = entries.compactMap { $0.id }.filter { !$0.isEmpty }
        primaryModel = try? c.decodeIfPresent(String.self, forKey: .primaryOrchestratorModelId)
    }

    public init(models: [String], primaryModel: String?) {
        self.models = models
        self.primaryModel = primaryModel
    }
}

public struct UsageState: Equatable, Sendable, Codable {
    public var promptTokens: Int
    public var completionTokens: Int
    public var cacheReadTokens: Int
    public var cacheCreationTokens: Int
    public var costUsd: Double?

    public static let empty = UsageState(
        promptTokens: 0, completionTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: nil
    )

    public init(promptTokens: Int, completionTokens: Int, cacheReadTokens: Int, cacheCreationTokens: Int, costUsd: Double?) {
        self.promptTokens = promptTokens
        self.completionTokens = completionTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheCreationTokens = cacheCreationTokens
        self.costUsd = costUsd
    }
}
#endif
