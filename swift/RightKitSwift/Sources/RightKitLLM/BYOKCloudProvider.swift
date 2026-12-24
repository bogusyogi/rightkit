/// The cloud providers a user's own key reaches. The raw values are stored ids: key accounts, consent
/// marks and the saved choice are filed under them.
public enum BYOKCloudProvider: String, CaseIterable, Identifiable, Codable, Sendable {
    case groq
    case openRouter

    public var id: String { rawValue }

    public var displayName: String {
        switch self {
        case .groq: "Groq"
        case .openRouter: "OpenRouter"
        }
    }

    public var llmProvider: LLMProvider {
        switch self {
        case .groq: .groq
        case .openRouter: .openRouter
        }
    }
}
