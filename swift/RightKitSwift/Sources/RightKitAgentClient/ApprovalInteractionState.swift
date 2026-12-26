#if !os(watchOS)
import Foundation
import RightKitStore

public enum ApprovalInteractionKind: String, Equatable, Codable, Sendable {
    case toolApproval
    case question
    case plan
}

public enum ApprovalInteractionStatus: Equatable, Codable, Sendable {
    case pending
    case submitting
    case resolved(approved: Bool)
    case failed(String)
    case stale

    public var isTerminal: Bool {
        switch self {
        case .resolved, .stale: return true
        case .pending, .submitting, .failed: return false
        }
    }
}

public struct ApprovalQuestion: Equatable, Codable, Sendable, Identifiable {
    public let id: String
    public let header: String?
    public let question: String

    public init(id: String, header: String? = nil, question: String) {
        self.id = id
        self.header = header
        self.question = question
    }
}

public enum ApprovalInteractionAction: Equatable, Sendable {
    case approve
    case decline
    case answer(String)
}

public struct ApprovalInteractionState: Equatable, Codable, Sendable, Identifiable {
    public let id: String
    public let kind: ApprovalInteractionKind
    public let title: String
    public let detail: String
    public let risk: String?
    public let questions: [ApprovalQuestion]
    public let effectTarget: String?
    public let effectFacts: String?
    public let proposedExecpolicyAmendment: [String]?
    public var status: ApprovalInteractionStatus

    public init(
        id: String,
        kind: ApprovalInteractionKind,
        title: String,
        detail: String = "",
        risk: String? = nil,
        questions: [ApprovalQuestion] = [],
        effectTarget: String? = nil,
        effectFacts: String? = nil,
        proposedExecpolicyAmendment: [String]? = nil,
        status: ApprovalInteractionStatus = .pending
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.detail = detail
        self.risk = risk
        self.questions = questions
        self.effectTarget = effectTarget
        self.effectFacts = effectFacts
        self.proposedExecpolicyAmendment = proposedExecpolicyAmendment
        self.status = status
    }

    public static func toolApproval(
        id: String, title: String, risk: String?, detail: String?, effectTarget: String? = nil,
        effectFacts: String? = nil, proposedExecpolicyAmendment: [String]? = nil
    ) -> Self {
        Self(
            id: id,
            kind: .toolApproval,
            title: title,
            detail: detail ?? "",
            risk: risk,
            effectTarget: effectTarget,
            effectFacts: effectFacts,
            proposedExecpolicyAmendment: proposedExecpolicyAmendment
        )
    }

    public static func question(id: String, questions: [ProtocolEvent.QuestionItem]) -> Self {
        Self(
            id: id,
            kind: .question,
            title: AgentClient.configuration.text.answerRequired,
            detail: questions.map { item in
                if let header = item.header { return "\(header): \(item.question)" }
                return item.question
            }.joined(separator: "\n"),
            questions: questions.enumerated().map { index, item in
                ApprovalQuestion(id: "\(id)-\(index)", header: item.header, question: item.question)
            }
        )
    }

    public static func plan(id: String, detail: String) -> Self {
        Self(id: id, kind: .plan, title: AgentClient.configuration.text.kindTitle(.plan), detail: detail)
    }

    public static func resolved(
        kind: ApprovalInteractionKind, id: String, approved: Bool
    ) -> Self {
        Self(
            id: id,
            kind: kind,
            title: AgentClient.configuration.text.kindTitle(kind),
            status: .resolved(approved: approved)
        )
    }

    public var canSubmit: Bool {
        if status == .pending { return true }
        if case .failed = status { return true }
        return false
    }

    @discardableResult
    public mutating func submit(_ action: ApprovalInteractionAction) -> Bool {
        guard canSubmit else { return false }
        if case .answer(let answer) = action,
           answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return false
        }
        switch (kind, action) {
        case (.toolApproval, .approve), (.toolApproval, .decline),
             (.plan, .approve), (.plan, .decline), (.question, .answer):
            status = .submitting
            return true
        default:
            return false
        }
    }

    @discardableResult
    public mutating func resolve(approved: Bool) -> Bool {
        guard status == .pending || status == .submitting else { return false }
        status = .resolved(approved: approved)
        return true
    }

    public mutating func fail(_ message: String) {
        guard !status.isTerminal else { return }
        status = .failed(message.isEmpty ? AgentClient.configuration.text.unableToSubmit : message)
    }

    public mutating func markStale() {
        guard !status.isTerminal else { return }
        status = .stale
    }
}

extension ProtocolEvent.ToolCall {
    public var shellAmendment: [String]? {
        guard name == "shell", let data = argumentsJson?.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let command = object["command"] as? String else { return nil }
        let words = command.split(whereSeparator: \.isWhitespace).map(String.init)
        return words.isEmpty ? nil : words
    }
}

extension ApprovalInteractionState {
    public func canAnswer(_ answer: String) -> Bool { canSubmit && ComposerSubmission.canSend(answer) }

    /// A typed answer is dropped once the request is no longer waiting for one.
    public var keepsAnswerDraft: Bool { status == .pending }
}
#endif
