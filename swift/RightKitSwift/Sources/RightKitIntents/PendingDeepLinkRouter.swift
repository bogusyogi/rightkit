import Foundation
import Observation

/// Wording a `PendingDeepLinkRouter` shows when a link can't be followed.
public struct PendingDeepLinkMessages: Sendable {
    public let invalidLink: String
    public let sessionUnavailable: @Sendable (String) -> String
    public let sessionCheckFailed: String

    public init(
        invalidLink: String,
        sessionUnavailable: @escaping @Sendable (String) -> String,
        sessionCheckFailed: String
    ) {
        self.invalidLink = invalidLink
        self.sessionUnavailable = sessionUnavailable
        self.sessionCheckFailed = sessionCheckFailed
    }
}

/// Holds the route of an opened link until the host follows it, and checks session links first.
@MainActor
@Observable
public final class PendingDeepLinkRouter<Route: Equatable & Sendable> {
    public private(set) var pendingRoute: Route?
    public private(set) var errorMessage: String?
    private let messages: PendingDeepLinkMessages
    private let parse: (URL) -> Route?

    public init(messages: PendingDeepLinkMessages, parse: @escaping (URL) -> Route?) {
        self.messages = messages
        self.parse = parse
    }

    @discardableResult
    public func handle(_ url: URL) -> Route? {
        guard let route = parse(url) else {
            pendingRoute = nil
            errorMessage = messages.invalidLink
            return nil
        }

        errorMessage = nil
        pendingRoute = route
        return route
    }

    @discardableResult
    public func receive(_ url: URL) -> Route? {
        handle(url)
    }

    public func clearPendingRoute() {
        pendingRoute = nil
    }

    public func clearError() {
        errorMessage = nil
    }

    public func reportError(_ message: String) {
        errorMessage = message
    }

    /// Returns the pending session's id once the list confirms it. A route that changed while the
    /// list loaded is left alone.
    public func resolvePending(
        sessionID: (Route) -> String?,
        listSessionIDs: @MainActor () async throws -> [String]
    ) async -> String? {
        guard let route = pendingRoute, let id = sessionID(route) else { return nil }

        do {
            let ids = try await listSessionIDs()
            guard pendingRoute == route else { return nil }
            guard ids.contains(id) else {
                pendingRoute = nil
                errorMessage = messages.sessionUnavailable(id)
                return nil
            }
            pendingRoute = nil
            return id
        } catch {
            guard pendingRoute == route else { return nil }
            pendingRoute = nil
            errorMessage = messages.sessionCheckFailed
            return nil
        }
    }
}
