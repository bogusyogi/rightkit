import Foundation

/// Custom-scheme routing between actions and URLs. The host supplies its scheme and route table;
/// the first route listed for an action is the one `url(for:)` builds.
public struct DeepLinkRoutes<Action: Hashable & Sendable>: Sendable {
    public let scheme: String
    private let routes: [(action: Action, names: [String])]

    public init(scheme: String, routes: [(action: Action, names: [String])]) {
        self.scheme = scheme
        self.routes = routes
    }

    /// Nil only when the table has no route for `action` or the route is not a valid URL.
    public func url(for action: Action) -> URL? {
        guard let name = routes.first(where: { $0.action == action })?.names.first else { return nil }
        return URL(string: "\(scheme)://\(name)")
    }

    public func action(for url: URL) -> Action? {
        guard url.scheme == scheme else { return nil }
        let route = url.host ?? url.pathComponents.dropFirst().first ?? ""
        return routes.first(where: { $0.names.contains(route) })?.action
    }
}
