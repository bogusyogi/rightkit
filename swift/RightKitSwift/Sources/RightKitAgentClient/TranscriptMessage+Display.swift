#if !os(watchOS)
/// What an approval row asks for, read from the id of the event that opened it.
public enum TranscriptApprovalKind: Sendable {
    case toolApproval
    case question
    case plan
    case none
}

extension TranscriptMessage {
    public var approvalKind: TranscriptApprovalKind {
        guard role == .approval else { return .none }
        if id.hasPrefix("userQuestionAsked-") { return .question }
        if id.hasPrefix("planPresented-") { return .plan }
        if id.hasPrefix("ap") { return .toolApproval }
        return .none
    }

    /// The zero-based version on screen; nil means the current one.
    public func versionPosition(viewing index: Int?) -> Int {
        index ?? priorVersions.count
    }

    /// The index to view after moving `delta` versions; nil again at the current one.
    public func versionIndex(steppingBy delta: Int, from index: Int?) -> Int? {
        let next = versionPosition(viewing: index) + delta
        if next >= priorVersions.count { return nil }
        return next >= 0 ? next : index
    }
}

extension TranscriptApprovalKind {
    /// Whether the card can be answered where it is shown: a plan or a question needs its host to handle it.
    public func canBeAnswered(resolvesPlans: Bool, answersQuestions: Bool) -> Bool {
        switch self {
        case .plan: resolvesPlans
        case .question: answersQuestions
        case .toolApproval, .none: true
        }
    }
}

extension TranscriptMessage {
    public var versionCount: Int { priorVersions.count + 1 }

    public func canStepVersionBack(viewing index: Int?) -> Bool { versionPosition(viewing: index) != 0 }

    /// Nil is the current text, the newest there is.
    public func canStepVersionForward(viewing index: Int?) -> Bool { index != nil }
}
#endif
