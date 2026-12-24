/// The sessions of one source reduced to one state: waiting comes before working, working before success.
public struct RightKitActivitySummary: Equatable, Sendable {
    public enum State: Equatable, Sendable {
        case working
        case waiting
        case success
        case idle
    }

    public let state: State
    public let sessions: [RightKitAgentSession]

    public init?(sessions: [RightKitAgentSession]) {
        guard !sessions.isEmpty else { return nil }
        self.sessions = sessions
        if sessions.contains(where: { $0.state == .waiting }) {
            state = .waiting
        } else if sessions.contains(where: { $0.state == .busy }) {
            state = .working
        } else if sessions.contains(where: { $0.state == .success }) {
            state = .success
        } else {
            state = .idle
        }
    }

    private var ordered: [RightKitAgentSession] {
        sessions.sorted { a, b in
            let rank: (RightKitAgentSession) -> Int = {
                switch $0.state { case .waiting: 0; case .busy: 1; case .success: 2; case .idle: 3 }
            }
            return rank(a) == rank(b) ? a.since > b.since : rank(a) < rank(b)
        }
    }

    /// The first `limit` sessions, the ones that wait first and the newest first within a state, and how many
    /// are left out.
    public func shown(limit: Int) -> (sessions: [RightKitAgentSession], hidden: Int) {
        let shown = Array(ordered.prefix(max(0, limit)))
        return (shown, max(0, sessions.count - shown.count))
    }
}
