import Foundation

public enum ProviderPreset: String, CaseIterable, Identifiable, Sendable {
    case anthropic, openai, openRouter, openCodeGo, openCodeZen, custom
    public var id: String { rawValue }

    public static func label(forHost host: String) -> String? {
        let matches = allCases.filter { URL(string: $0.baseURL)?.host == host }
        return matches.count == 1 ? matches.first?.label : nil
    }

    public var label: String {
        switch self {
        case .anthropic: return "Anthropic"
        case .openai: return "OpenAI"
        case .openRouter: return "OpenRouter"
        case .openCodeGo: return "OpenCode Go"
        case .openCodeZen: return "OpenCode Zen"
        case .custom: return "Custom endpoint"
        }
    }

    public var wireProtocol: ProviderAccount.WireProtocol {
        switch self {
        case .anthropic: return .anthropic
        default: return .openai
        }
    }

    public var baseURL: String {
        switch self {
        case .anthropic: return "https://api.anthropic.com"
        case .openai: return "https://api.openai.com/v1"
        case .openRouter: return "https://openrouter.ai/api/v1"
        case .openCodeGo: return OpenCodeService.go.baseURL
        case .openCodeZen: return OpenCodeService.zen.baseURL
        case .custom: return ""
        }
    }

    public var model: String {
        switch self {
        case .anthropic: return "claude-sonnet-4-5"
        case .openai: return "gpt-5.1"
        case .openRouter: return "z-ai/glm-5.3-flash"
        case .openCodeGo, .openCodeZen: return ""
        case .custom: return ""
        }
    }
}

extension ProviderPreset {
    /// The preset's name for a host, else the host itself.
    public static func displayName(forHost host: String) -> String { label(forHost: host) ?? host }
}
