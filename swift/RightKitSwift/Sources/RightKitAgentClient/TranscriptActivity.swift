#if !os(watchOS)
// What a session is doing, read from its transcript: waiting on the person, working or idle.
public enum TranscriptActivity: Equatable, Sendable {
    case waiting(ApprovalInteractionState)
    case working(lastText: String?)
    case idle

    public static func of(_ messages: [TranscriptMessage], busy: Bool) -> TranscriptActivity {
        if let interaction = messages.reversed().compactMap(\.interaction).first(where: {
            !$0.status.isTerminal
        }) {
            return .waiting(interaction)
        }
        let active = busy
            || messages.contains(where: { $0.streaming || $0.toolActivity?.status == .running })
        return active ? .working(lastText: messages.last?.text) : .idle
    }
}
#endif
