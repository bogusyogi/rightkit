import Foundation

public enum RightKitSessionRunState: Equatable, Sendable {
    case busy
    case waiting
    case success
    case idle
}

public protocol RightKitWatchedSession {
    var id: String { get }
    var since: Date { get }
    var runState: RightKitSessionRunState { get }
}

public struct RightKitSessionCompletionWatcher<Session: RightKitWatchedSession> {
    public enum Reason: Equatable, Sendable {
        case finished
        case blocked

        public func pick<Value>(finished: Value, blocked: Value) -> Value {
            self == .blocked ? blocked : finished
        }
    }

    public struct Event {
        public let session: Session
        public let reason: Reason
        public let providerID: String
    }

    private var previous: [String: RightKitSessionRunState] = [:]
    private var hasSeeded = false

    public init() {}

    public mutating func absorb(_ sessions: [String: [Session]]) -> [Event] {
        var current: [String: RightKitSessionRunState] = [:]
        var events: [Event] = []

        for (providerID, live) in sessions {
            for session in live {
                let key = "\(providerID)\u{1}\(session.id)"
                current[key] = session.runState
                guard hasSeeded, let was = previous[key] else { continue }
                guard let reason = Self.reason(from: was, to: session.runState) else { continue }
                events.append(Event(session: session, reason: reason, providerID: providerID))
            }
        }

        previous = current
        hasSeeded = true
        return events.sorted { $0.session.since > $1.session.since }
    }

    /// The one completion to announce when several land together: that of the newest session. Every
    /// reading is still recorded.
    public mutating func newest(_ sessions: [String: [Session]]) -> Event? {
        absorb(sessions).first
    }

    public static func reason(from was: RightKitSessionRunState, to now: RightKitSessionRunState) -> Reason? {
        guard was == .busy else { return nil }
        switch now {
        case .success: return .finished
        case .idle:    return .finished
        case .waiting: return .blocked
        case .busy:    return nil
        }
    }
}

extension RightKitSessionCompletionWatcher.Event: Equatable where Session: Equatable {}
