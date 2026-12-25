/// Whether agent work is held, from the engine's stop flag.
public enum NeedsAgentHold: Equatable, Sendable {
    case running
    case stopped
    /// The engine did not say; treated as held.
    case unknown

    public init(stopped: Bool?) {
        switch stopped {
        case false?: self = .running
        case true?: self = .stopped
        case nil: self = .unknown
        }
    }
}

extension NeedsYouModel {
    public var agentHold: NeedsAgentHold { NeedsAgentHold(stopped: stopped) }
}

extension InboxModel {
    /// The proposed rules waiting for an answer, listed before the active ones.
    public var waitingRules: [RuleRow] { rules.filter { !$0.active } }

    public var activeRules: [RuleRow] { rules.filter { $0.active } }
}
