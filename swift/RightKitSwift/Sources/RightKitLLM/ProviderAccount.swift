// A bring-your-own-key provider account and its wire protocol. The host supplies wording.
import Foundation

public enum OpenCodeService: String, CaseIterable, Identifiable, Sendable {
    case go, zen
    public var id: String { rawValue }
    public var label: String { self == .go ? "OpenCode Go" : "OpenCode Zen" }
    public var baseURL: String { self == .go ? "https://opencode.ai/zen/go/v1" : "https://opencode.ai/zen/v1" }
}

public struct ProviderAccount: Codable, Identifiable, Equatable, Sendable {
    public enum WireProtocol: String, Codable, CaseIterable, Sendable {
        case anthropic
        case openai

        public var defaultBaseURL: String {
            switch self {
            case .anthropic: return "https://api.anthropic.com"
            case .openai: return "https://api.openai.com/v1"
            }
        }
    }

    public enum AuthMode: String, Codable, CaseIterable, Sendable {
        case apiKey
        case oauth
    }

    public var id: String
    public var label: String
    public var wireProtocol: WireProtocol
    public var baseURL: String
    public var model: String
    public var authMode: AuthMode

    /// `message` when this account or the requested model is one the host no longer runs, else nil.
    public func refusal(
        model requested: String, removedAccountID: String, removedModelID: String, message: String
    ) -> String? {
        id == removedAccountID || requested == removedModelID ? message : nil
    }

    public var openCodeService: OpenCodeService? {
        guard let url = URL(string: baseURL), url.host == "opencode.ai" else { return nil }
        switch url.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")) {
        case "zen/go/v1": return .go
        case "zen/v1": return .zen
        default: return nil
        }
    }

    public init(
        id: String = UUID().uuidString,
        label: String,
        wireProtocol: WireProtocol,
        baseURL: String,
        model: String,
        authMode: AuthMode = .apiKey
    ) {
        self.id = id
        self.label = label
        self.wireProtocol = wireProtocol
        self.baseURL = baseURL
        self.model = model
        self.authMode = authMode
    }

    enum CodingKeys: String, CodingKey {
        case id, label, wireProtocol, baseURL, model, authMode
    }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        id = try values.decode(String.self, forKey: .id)
        label = try values.decode(String.self, forKey: .label)
        wireProtocol = try values.decode(WireProtocol.self, forKey: .wireProtocol)
        baseURL = try values.decode(String.self, forKey: .baseURL)
        model = try values.decode(String.self, forKey: .model)
        authMode = try values.decodeIfPresent(AuthMode.self, forKey: .authMode) ?? .apiKey
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(id, forKey: .id)
        try values.encode(label, forKey: .label)
        try values.encode(wireProtocol, forKey: .wireProtocol)
        try values.encode(baseURL, forKey: .baseURL)
        try values.encode(model, forKey: .model)
        try values.encode(authMode, forKey: .authMode)
    }
}
