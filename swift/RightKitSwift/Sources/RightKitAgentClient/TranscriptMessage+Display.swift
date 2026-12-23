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
