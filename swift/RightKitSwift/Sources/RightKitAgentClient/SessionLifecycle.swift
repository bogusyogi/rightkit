#if !os(watchOS)
import Foundation

/// A sequenced session event. A `kind` of `streamResyncRequired` makes the coordinator reload history.
public protocol SessionLifecycleEvent: Sendable {
    var seq: Int { get }
    var kind: String { get }
}

public protocol SessionLifecycleTransport<Event>: Sendable {
    associatedtype Event: SessionLifecycleEvent
    func eventHistory(session id: String) async throws -> [Event]
    func events(session id: String, after sequence: Int) -> AsyncThrowingStream<Event, Error>
}

/// Status wording; the host replaces what it needs.
public struct SessionLifecycleLabels: Sendable {
    public var httpFailure: @Sendable (Int) -> String = { "The daemon returned HTTP \($0)." }
    public var networkUnavailable = "The network is unavailable."
    public var invalidResponse = "The daemon sent an invalid response."
    public var notConfigured = "No daemon is configured."
    public var cancelled = "The connection was cancelled."
    public var restoringHistory = "Restoring session history…"
    public var lostConnection = "Lost the connection."
    public var backgroundExpired = "Background time expired. Return to the app to reconnect."
    public var backgroundTaskName = "rightkit.session.linger"

    public init() {}
}

public enum SessionLifecycleStatus: Equatable, Sendable {
    case unpaired
    case connecting
    case live
    case unauthorized
    case offline(String)
    case cancelled

    public var isLive: Bool {
        self == .live
    }

    public var isTerminalCredentialFailure: Bool {
        self == .unauthorized
    }
}

public struct SessionLifecycleSnapshot: Equatable, Sendable {
    public let sessionID: String
    public let status: SessionLifecycleStatus
    public let eventCursor: Int
    public let retryDelay: TimeInterval
    public let streamActive: Bool
    public let backgroundLingerActive: Bool

    public init(
        sessionID: String,
        status: SessionLifecycleStatus,
        eventCursor: Int,
        retryDelay: TimeInterval,
        streamActive: Bool,
        backgroundLingerActive: Bool
    ) {
        self.sessionID = sessionID
        self.status = status
        self.eventCursor = eventCursor
        self.retryDelay = retryDelay
        self.streamActive = streamActive
        self.backgroundLingerActive = backgroundLingerActive
    }
}

public enum SessionLifecycleScenePhase: Sendable {
    case active
    case inactive
    case background
}

public enum SessionLifecycleTiming {
    public static let retryInitial: TimeInterval = 1
    public static let retryMaximum: TimeInterval = 15
    public static let backgroundLingerMaximum: TimeInterval = 25
    public static let refreshTimeout: TimeInterval = 10

    public static func boundedBackgroundLinger(_ requested: TimeInterval) -> TimeInterval {
        min(max(0, requested), backgroundLingerMaximum)
    }

    public static func nextRetryDelay(after current: TimeInterval) -> TimeInterval {
        guard current > 0 else { return retryInitial }
        return min(current * 2, retryMaximum)
    }
}

public enum SessionLifecycleFailure {
    public static func message(for error: Error, labels: SessionLifecycleLabels) -> String {
        switch error {
        case DaemonError.http(let status, _):
            return labels.httpFailure(status)
        case DaemonError.transport(let message):
            return message.isEmpty ? labels.networkUnavailable : message
        case DaemonError.decoding:
            return labels.invalidResponse
        case DaemonError.notConfigured:
            return labels.notConfigured
        case DaemonError.cancelled:
            return labels.cancelled
        case let urlError as URLError:
            return urlError.localizedDescription.isEmpty
                ? labels.networkUnavailable
                : urlError.localizedDescription
        default:
            return error.localizedDescription.isEmpty
                ? labels.networkUnavailable
                : error.localizedDescription
        }
    }

    public static func isUnauthorized(_ error: Error) -> Bool {
        guard case DaemonError.http(let status, _) = error else { return false }
        return status == 401 || status == 403
    }

    public static func isCancellation(_ error: Error) -> Bool {
        if error is CancellationError { return true }
        if case DaemonError.cancelled = error { return true }
        return false
    }
}
#endif
