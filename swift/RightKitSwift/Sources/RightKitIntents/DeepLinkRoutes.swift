import Foundation

/// Custom-scheme routing between actions and URLs. The host supplies its scheme and route table;
/// the first route listed for an action is the one `url(for:)` builds.
public struct DeepLinkRoutes<Action: Hashable & Sendable>: Sendable {
    public let scheme: String
    private let routes: [(action: Action, names: [String])]
    private let matchesPath: Bool

    /// With `matchesPath` false only a URL's host names a route; a URL without one matches nothing.
    public init(scheme: String, routes: [(action: Action, names: [String])], matchesPath: Bool = true) {
        self.scheme = scheme
        self.routes = routes
        self.matchesPath = matchesPath
    }

    /// Nil only when the table has no route for `action` or the route is not a valid URL.
    public func url(for action: Action) -> URL? {
        guard let name = routes.first(where: { $0.action == action })?.names.first else { return nil }
        return URL(string: "\(scheme)://\(name)")
    }

    public func action(for url: URL) -> Action? {
        guard url.scheme == scheme else { return nil }
        let route = url.host ?? (matchesPath ? url.pathComponents.dropFirst().first : nil) ?? ""
        return routes.first(where: { $0.names.contains(route) })?.action
    }
}
