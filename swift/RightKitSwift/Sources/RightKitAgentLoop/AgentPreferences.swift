import Foundation

/// The providers the agent can call. The raw values are stored in preferences and name the Keychain accounts.
public enum AgentProviderKind: String, CaseIterable, Identifiable, Sendable {
    case anthropic
    case openAICompatible

    public var id: String { rawValue }

    public var defaultEndpoint: String {
        switch self {
        case .anthropic: "https://api.anthropic.com/v1/messages"
        case .openAICompatible: "https://api.openai.com/v1/chat/completions"
        }
    }

    public var endpointEditable: Bool { self == .openAICompatible }
}

/// The agent's settings, read from UserDefaults under keys the app supplies.
public struct AgentPreferences: Sendable {
    public let enabled: String
    public let provider: String
    public let model: String
    public let endpoint: String
    public let priceIn: String
    public let priceOut: String
    public let shareChatText: String

    public init(enabled: String, provider: String, model: String, endpoint: String,
                priceIn: String, priceOut: String, shareChatText: String) {
        self.enabled = enabled
        self.provider = provider
        self.model = model
        self.endpoint = endpoint
        self.priceIn = priceIn
        self.priceOut = priceOut
        self.shareChatText = shareChatText
    }

    private var defaults: UserDefaults { .standard }
    public var isEnabled: Bool { defaults.bool(forKey: enabled) }
    public var providerKind: AgentProviderKind? { defaults.string(forKey: provider).flatMap(AgentProviderKind.init(rawValue:)) }
    public var modelID: String { (defaults.string(forKey: model) ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    public var shareChat: Bool { defaults.bool(forKey: shareChatText) }
    public var priceInPerMTok: Double { defaults.double(forKey: priceIn) }
    public var priceOutPerMTok: Double { defaults.double(forKey: priceOut) }

    public func endpointURL(for kind: AgentProviderKind) -> String {
        guard kind.endpointEditable else { return kind.defaultEndpoint }
        let typed = (defaults.string(forKey: endpoint) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return typed.isEmpty ? kind.defaultEndpoint : typed
    }
}
