import Foundation
import RightKitStore

public enum WorkspaceDeepLinkRoute: Equatable, Sendable {
    case pairing
    case sessions
    case newSession
    case session(id: String)
    case localProject(ref: String)
    case localGit(ref: String)
    case localPullRequests(ref: String)

    /// The session this route opens, if it opens one.
    public var sessionID: String? {
        guard case .session(let id) = self else { return nil }
        return id
    }
}

public struct WorkspaceDeepLinkRouteParser: Sendable {
    public let scheme: String

    public init(scheme: String) {
        self.scheme = scheme.lowercased()
    }

    public func parse(_ url: URL) -> WorkspaceDeepLinkRoute? {
        guard url.scheme?.lowercased() == scheme,
              url.user == nil,
              url.port == nil,
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false)
        else {
            return nil
        }

        guard let route = Self.route(from: components) else { return nil }
        return route
    }

    /// The link `parse` reads back as `route`, or the session list's link when the route's id cannot be put in one.
    public func url(for route: WorkspaceDeepLinkRoute) -> URL {
        let path: String
        switch route {
        case .pairing: path = "pair"
        case .sessions: path = "sessions"
        case .newSession: path = "new-session"
        case .session(let id): path = "session/" + (DeepLinkComponent.encoded(id) ?? id)
        case .localProject(let ref): path = "project/" + (DeepLinkComponent.encoded(ref) ?? ref)
        case .localGit(let ref): path = "git/" + (DeepLinkComponent.encoded(ref) ?? ref)
        case .localPullRequests(let ref): path = "pulls/" + (DeepLinkComponent.encoded(ref) ?? ref)
        }
        if let url = URL(string: "\(scheme)://\(path)"), parse(url) == route { return url }
        return URL(string: "\(scheme)://sessions")!
    }

    public static func validatedID(_ raw: String?) -> String? {
        guard let raw, let decoded = raw.removingPercentEncoding else { return nil }
        let id = decoded.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !id.isEmpty,
              id == decoded,
              id.rangeOfCharacter(from: .controlCharacters) == nil,
              !id.contains("/"),
              !id.contains("\\")
        else {
            return nil
        }
        return id
    }

    private static func querySessionID(from components: URLComponents) -> String? {
        let names = ["id", "session", "sessionid", "session_id"]
        for name in names {
            guard let raw = components.queryItems?.first(where: { $0.name.lowercased() == name })?.value else {
                continue
            }
            if let id = validatedID(raw) { return id }
        }
        return nil
    }

    private static func route(from components: URLComponents) -> WorkspaceDeepLinkRoute? {
        let parts = components.path
            .split(separator: "/", omittingEmptySubsequences: true)
            .map(String.init)
        if let host = components.host?.lowercased(), !host.isEmpty {
            return hostRoute(host, parts: parts, components: components)
        }
        return pathRoute(parts: parts, components: components)
    }

    private static func hostRoute(
        _ host: String,
        parts: [String],
        components: URLComponents
    ) -> WorkspaceDeepLinkRoute? {
        switch host {
        case "pair":
            return parts.isEmpty && components.queryItems?.isEmpty != false ? .pairing : nil
        case "new-session", "new":
            return parts.isEmpty && components.queryItems?.isEmpty != false ? .newSession : nil
        case "sessions":
            return parts.isEmpty ? .sessions : nil
        case "session":
            guard parts.count <= 1 else { return nil }
            let id = querySessionID(from: components) ?? validatedID(parts.first)
            return id.map(WorkspaceDeepLinkRoute.session)
        case "project", "git", "pulls":
            guard parts.count == 1,
                  components.queryItems?.isEmpty != false,
                  let ref = validatedID(parts[0])
            else { return nil }
            switch host {
            case "project": return .localProject(ref: ref)
            case "git": return .localGit(ref: ref)
            default: return .localPullRequests(ref: ref)
            }
        default:
            return nil
        }
    }

    private static func pathRoute(
        parts: [String],
        components: URLComponents
    ) -> WorkspaceDeepLinkRoute? {
        if parts.isEmpty {
            return querySessionID(from: components).map(WorkspaceDeepLinkRoute.session)
        }

        let first = parts[0].lowercased()
        let hasNoQuery = components.queryItems?.isEmpty != false
        if first == "pair", parts.count == 1, hasNoQuery { return .pairing }
        if first == "sessions", parts.count == 1, hasNoQuery { return .sessions }
        if first == "new-session", parts.count == 1, hasNoQuery { return .newSession }
        if parts.count == 2, hasNoQuery, let ref = validatedID(parts[1]) {
            switch first {
            case "project": return .localProject(ref: ref)
            case "git": return .localGit(ref: ref)
            case "pulls": return .localPullRequests(ref: ref)
            default: break
            }
        }
        guard first == "session", parts.count <= 2 else { return nil }
        let id = querySessionID(from: components)
            ?? validatedID(parts.count == 2 ? parts[1] : nil)
        return id.map(WorkspaceDeepLinkRoute.session)
    }
}

public struct ExternalSchemeClassifier: Sendable {
    public let internalSchemes: Set<String>

    /// - Parameter internalSchemes: the schemes that open without asking.
    public init(internalSchemes: Set<String>) {
        self.internalSchemes = Set(internalSchemes.map { $0.lowercased() })
    }

    public func requiresExternalConsent(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), !scheme.isEmpty else { return false }
        return !internalSchemes.contains(scheme)
    }

    public func consentKey(for url: URL) -> String? {
        guard let scheme = url.scheme?.lowercased(), !scheme.isEmpty else { return nil }
        return scheme
    }
}
