#if !os(watchOS)
import Foundation

public enum MessageRole: String, Sendable {
    case user, assistant, tool, approval, error
}

public struct TranscriptMessageVersion: Identifiable, Equatable, Sendable {
    public enum Reason: String, Sendable, Equatable {
        case edit
        case retry
    }

    public let id: String
    public let text: String
    public let diff: String?
    public let reason: Reason
    public let createdAt: Date

    public init(
        id: String = UUID().uuidString,
        text: String,
        diff: String? = nil,
        reason: Reason = .edit,
        createdAt: Date = Date()
    ) {
        self.id = id
        self.text = text
        self.diff = diff
        self.reason = reason
        self.createdAt = createdAt
    }
}

public struct TranscriptMessage: Identifiable, Equatable, Sendable {
    public let id: String
    public var role: MessageRole
    public var text: String
    public var toolCallId: String?
    public var streaming: Bool
    public var nonce: String?
    public var diff: String?
    public var toolActivity: ToolActivity?
    public var interaction: ApprovalInteractionState?
    public var priorVersions: [TranscriptMessageVersion]
    public var isCompactionBoundary: Bool
    public var delivery: MessageDeliveryReceipt?

    /// The tool card to draw; only a tool message shows one.
    public var renderedToolActivity: ToolActivity? { role == .tool ? toolActivity : nil }

    /// The request card to draw; only an approval message shows one.
    public var renderedInteraction: ApprovalInteractionState? { role == .approval ? interaction : nil }

    public init(
        id: String, role: MessageRole, text: String,
        toolCallId: String? = nil, streaming: Bool = false, nonce: String? = nil,
        diff: String? = nil,
        toolActivity: ToolActivity? = nil,
        interaction: ApprovalInteractionState? = nil,
        priorVersions: [TranscriptMessageVersion] = [],
        isCompactionBoundary: Bool = false
    ) {
        self.id = id
        self.role = role
        self.text = text
        self.toolCallId = toolCallId
        self.streaming = streaming
        self.nonce = nonce
        self.diff = diff
        self.toolActivity = toolActivity ?? transcriptToolProjection(
            role: role, text: text, toolCallId: toolCallId
        )
        self.interaction = interaction ?? transcriptInteractionProjection(
            id: id, role: role, text: text, toolCallId: toolCallId
        )
        self.priorVersions = priorVersions
        self.isCompactionBoundary = isCompactionBoundary
    }

    public var hasVersionHistory: Bool { !priorVersions.isEmpty }

    public var artifactRef: ArtifactRecord? {
        guard role == .tool, let activity = toolActivity, activity.status == .succeeded else { return nil }
        return ArtifactRecord.fromToolResult(toolName: activity.name, output: activity.output)
    }

    public mutating func pushVersion(
        newText: String, newDiff: String? = nil, reason: TranscriptMessageVersion.Reason
    ) {
        priorVersions.append(TranscriptMessageVersion(text: text, diff: diff, reason: reason, createdAt: Date()))
        text = newText
        diff = newDiff
    }
}

public struct DisplayEventMessage: Sendable {
    public let role: MessageRole
    public let text: String
    public let toolCallId: String?
    public var diff: String?
    public var toolActivity: ToolActivity?
    public var interaction: ApprovalInteractionState?

    public init(
        role: MessageRole,
        text: String,
        toolCallId: String?,
        diff: String? = nil,
        toolActivity: ToolActivity? = nil,
        interaction: ApprovalInteractionState? = nil
    ) {
        self.role = role
        self.text = text
        self.toolCallId = toolCallId
        self.diff = diff
        self.toolActivity = toolActivity
        self.interaction = interaction
    }
}

public func looksLikeUnifiedDiff(_ text: String) -> Bool {
    text.hasPrefix("--- ") || text.hasPrefix("+++ ")
        || text.contains("\n@@ ") || text.hasPrefix("@@ ")
}

private func transcriptToolProjection(
    role: MessageRole, text: String, toolCallId: String?
) -> ToolActivity? {
    guard role == .tool, let toolCallId else { return nil }
    let resolved = text.hasPrefix("\u{2713}") || text.hasPrefix("\u{2717}")
    let skipped = text.hasPrefix("\u{2717}")
    let name = text.trimmingCharacters(in: CharacterSet(charactersIn: "\u{2713}\u{2717} "))
    return ToolActivity(
        id: toolCallId,
        name: name,
        status: resolved ? (skipped ? .failed(AgentClient.configuration.text.toolSkipped) : .succeeded) : .running
    )
}

private func transcriptInteractionProjection(
    id: String, role: MessageRole, text: String, toolCallId: String?
) -> ApprovalInteractionState? {
    guard role == .approval, let toolCallId else { return nil }
    if id.hasPrefix("ap") {
        return .toolApproval(id: toolCallId, title: text, risk: nil, detail: "")
    }
    if id.hasPrefix("userQuestionAsked-") {
        return ApprovalInteractionState(
            id: toolCallId,
            kind: .question,
            title: AgentClient.configuration.text.answerRequired,
            detail: text,
            questions: [ApprovalQuestion(id: "\(toolCallId)-0", question: text)]
        )
    }
    if id.hasPrefix("planPresented-") {
        return .plan(id: toolCallId, detail: text)
    }
    return nil
}
#endif
