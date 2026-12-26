import Foundation
import Observation

public struct CallbackURLRequest: Equatable, Sendable {
    public let action: CallbackURLAction
    public let parameters: [String: String]
    public let successURL: URL?
    public let errorURL: URL?
    public let sourceName: String?

    public init(
        action: CallbackURLAction,
        parameters: [String: String],
        successURL: URL?,
        errorURL: URL?,
        sourceName: String?
    ) {
        self.action = action
        self.parameters = parameters
        self.successURL = successURL
        self.errorURL = errorURL
        self.sourceName = sourceName
    }
}

public enum CallbackURLAction: String, CaseIterable, Sendable {
    case insertPrompt = "insert-prompt"
    case newSession = "new-session"
    case openSession = "open-session"
    case runPromptTemplate = "run-prompt-template"

    public static let requiresConfirmation: Set<CallbackURLAction> = []
}

public enum CallbackURLProgress: Equatable, Sendable {
    case idle
    case awaitingConfirmation(CallbackURLAction)
    case running(CallbackURLAction)
    case succeeded(CallbackURLAction)
    case failed(CallbackURLAction, reason: String)
}

public enum CallbackURLHandler {
    /// - Parameter redirectSchemes: the schemes `x-success` and `x-error` may point at; others are dropped.
    public static func parse(_ url: URL, redirectSchemes: Set<String>) -> CallbackURLRequest? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            return nil
        }

        let pathParts = components.path
            .split(separator: "/", omittingEmptySubsequences: true)
            .map(String.init)
        let actionToken: String?
        if let host = components.host?.lowercased(), host == "x-callback-url" {
            actionToken = pathParts.first
        } else if pathParts.first?.lowercased() == "x-callback-url" {
            actionToken = pathParts.count > 1 ? pathParts[1] : nil
        } else {
            actionToken = nil
        }

        guard let token = actionToken?.lowercased(),
              let action = CallbackURLAction(rawValue: token)
        else {
            return nil
        }

        var parameters: [String: String] = [:]
        var successURL: URL?
        var errorURL: URL?
        var sourceName: String?

        for item in components.queryItems ?? [] {
            guard let rawValue = item.value else { continue }
            switch item.name {
            case "x-success":
                successURL = sanitizedRedirect(rawValue, redirectSchemes)
            case "x-error":
                errorURL = sanitizedRedirect(rawValue, redirectSchemes)
            case "x-source":
                sourceName = sanitizedSourceName(rawValue)
            default:
                if let sanitized = sanitizedParameterValue(rawValue) {
                    parameters[item.name] = sanitized
                }
            }
        }

        return CallbackURLRequest(
            action: action,
            parameters: parameters,
            successURL: successURL,
            errorURL: errorURL,
            sourceName: sourceName
        )
    }

    /// The URL `parse` reads back as this action and these parameters.
    public static func url(
        scheme: String, action: CallbackURLAction, parameters: KeyValuePairs<String, String> = [:],
        source: String? = nil
    ) -> URL? {
        var items = parameters.map { ($0.key, $0.value) }
        if let source { items.append(("x-source", source)) }
        var components = URLComponents()
        components.scheme = scheme
        components.host = "x-callback-url"
        components.path = "/" + action.rawValue
        // `parse` decodes a value once more than URLComponents does, so it is encoded once more here.
        let unreserved = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        if !items.isEmpty {
            components.queryItems = items.map {
                URLQueryItem(name: $0.0, value: $0.1.addingPercentEncoding(withAllowedCharacters: unreserved))
            }
        }
        return components.url
    }

    private static func sanitizedRedirect(_ raw: String, _ allowedRedirectSchemes: Set<String>) -> URL? {
        guard let decoded = raw.removingPercentEncoding,
              let url = URL(string: decoded),
              let scheme = url.scheme?.lowercased(),
              allowedRedirectSchemes.contains(scheme)
        else {
            return nil
        }
        return url
    }

    private static func sanitizedSourceName(_ raw: String) -> String? {
        guard let decoded = raw.removingPercentEncoding else { return nil }
        let trimmed = decoded.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 120,
              trimmed.rangeOfCharacter(from: .controlCharacters) == nil
        else {
            return nil
        }
        return trimmed
    }

    private static func sanitizedParameterValue(_ raw: String) -> String? {
        guard let decoded = raw.removingPercentEncoding else { return nil }
        guard decoded.count <= 4096,
              decoded.rangeOfCharacter(from: .controlCharacters) == nil
        else {
            return nil
        }
        return decoded
    }
}

@MainActor
@Observable
public final class CallbackURLController {
    public private(set) var progress: CallbackURLProgress = .idle
    private var pendingRequest: CallbackURLRequest?
    public private(set) var incoming: CallbackURLRequest?

    public init() {}

    public func receive(_ request: CallbackURLRequest) { incoming = request }

    public func consume() { incoming = nil }

    public var statusLine: String? {
        switch progress {
        case .idle: return nil
        case .running(let action): return "Running \(action.rawValue)…"
        case .succeeded(let action): return "\(action.rawValue) done"
        case .failed(let action, let reason): return "\(action.rawValue) failed: \(reason)"
        case .awaitingConfirmation(let action): return "Confirm \(action.rawValue)"
        }
    }

    public struct CallbackURLFailure: Error, Equatable, Sendable {
        public let message: String
        public init(_ message: String) { self.message = message }
    }

    public func begin(
        _ request: CallbackURLRequest,
        perform: @MainActor (CallbackURLRequest) async -> Result<Void, CallbackURLFailure>
    ) async {
        pendingRequest = request
        if CallbackURLAction.requiresConfirmation.contains(request.action) {
            progress = .awaitingConfirmation(request.action)
            return
        }
        await run(request, perform: perform)
    }

    public func confirm(perform: @MainActor (CallbackURLRequest) async -> Result<Void, CallbackURLFailure>) async {
        guard case .awaitingConfirmation(let action) = progress,
              let request = pendingRequest,
              request.action == action
        else {
            return
        }
        await run(request, perform: perform)
    }

    public func cancel() {
        pendingRequest = nil
        progress = .idle
    }

    public var redirectURL: URL? {
        switch progress {
        case .succeeded:
            return pendingRequest?.successURL
        case .failed:
            return pendingRequest?.errorURL
        default:
            return nil
        }
    }

    private func run(
        _ request: CallbackURLRequest,
        perform: @MainActor (CallbackURLRequest) async -> Result<Void, CallbackURLFailure>
    ) async {
        progress = .running(request.action)
        let result = await perform(request)
        switch result {
        case .success:
            progress = .succeeded(request.action)
        case .failure(let reason):
            progress = .failed(request.action, reason: reason.message)
        }
    }
}
