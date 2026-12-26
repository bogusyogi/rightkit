#if !os(watchOS)
/// The host's words for an audit log entry.
public struct LocalAuditWording: Sendable {
    public var sessionStarted: String
    public var turnSubmitted: @Sendable (_ preview: String) -> String
    public var toolApproval: @Sendable (_ tool: String, _ outcome: String) -> String
    public var toolSucceeded: @Sendable (_ tool: String) -> String
    public var toolFailed: @Sendable (_ tool: String) -> String
    public var unnamedTool: String
    public var approved: String
    public var denied: String
    public var budgetExceeded: String
    public var contextCompacted: @Sendable (_ dropped: Int) -> String
    public var turnInterrupted: String
    public var journalRepaired: String

    public init(
        sessionStarted: String,
        turnSubmitted: @escaping @Sendable (_ preview: String) -> String,
        toolApproval: @escaping @Sendable (_ tool: String, _ outcome: String) -> String,
        toolSucceeded: @escaping @Sendable (_ tool: String) -> String,
        toolFailed: @escaping @Sendable (_ tool: String) -> String,
        unnamedTool: String,
        approved: String,
        denied: String,
        budgetExceeded: String,
        contextCompacted: @escaping @Sendable (_ dropped: Int) -> String,
        turnInterrupted: String,
        journalRepaired: String
    ) {
        self.sessionStarted = sessionStarted
        self.turnSubmitted = turnSubmitted
        self.toolApproval = toolApproval
        self.toolSucceeded = toolSucceeded
        self.toolFailed = toolFailed
        self.unnamedTool = unnamedTool
        self.approved = approved
        self.denied = denied
        self.budgetExceeded = budgetExceeded
        self.contextCompacted = contextCompacted
        self.turnInterrupted = turnInterrupted
        self.journalRepaired = journalRepaired
    }
}

extension LocalAuditEvent {
    /// The entry in one line. An outcome or kind the host has no word for is shown as the engine wrote it.
    public func summary(_ words: LocalAuditWording) -> String {
        switch event {
        case .sessionStarted:
            return words.sessionStarted
        case let .turnSubmitted(preview):
            return words.turnSubmitted(preview ?? "")
        case let .toolApproval(tool, outcome):
            let word: String
            switch outcome {
            case .approved: word = words.approved
            case .denied: word = words.denied
            case let .reported(reported): word = reported
            }
            return words.toolApproval(tool ?? words.unnamedTool, word)
        case let .toolCall(tool, succeeded):
            let name = tool ?? words.unnamedTool
            return succeeded ? words.toolSucceeded(name) : words.toolFailed(name)
        case .budgetExceeded:
            return words.budgetExceeded
        case let .contextCompacted(dropped):
            return words.contextCompacted(dropped)
        case .turnInterrupted:
            return words.turnInterrupted
        case .journalRepaired:
            return words.journalRepaired
        case let .unknown(kind):
            return kind
        }
    }

    /// The policy rule to show under the entry, when one was recorded.
    public var shownRule: String? {
        guard let rule, !rule.isEmpty else { return nil }
        return rule
    }
}
#endif
