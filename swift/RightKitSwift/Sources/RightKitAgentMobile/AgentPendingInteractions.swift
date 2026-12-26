#if !os(watchOS)
import Foundation
import Observation
import RightKitAgentClient

public struct LocalAskUserQuestion: Identifiable, Equatable, Sendable {
    public let id: String
    public let header: String?
    public let question: String
    public let options: [String]
    public let multiSelect: Bool

    public init(
        id: String,
        header: String? = nil,
        question: String,
        options: [String] = [],
        multiSelect: Bool = false
    ) {
        self.id = id
        self.header = header
        self.question = question
        self.options = options
        self.multiSelect = multiSelect
    }
}

public struct LocalAskUserAnswer: Equatable, Sendable {
    public let questionId: String
    public let selectedOptions: [String]
    public let freeText: String?

    public init(questionId: String, selectedOptions: [String], freeText: String?) {
        self.questionId = questionId
        self.selectedOptions = selectedOptions
        self.freeText = freeText
    }
}

public struct LocalPendingQuestion: Identifiable, Equatable, Sendable {
    public let id: String
    public let questions: [LocalAskUserQuestion]

    public init(id: String, questions: [LocalAskUserQuestion]) {
        self.id = id
        self.questions = questions
    }
}

public struct LocalPendingPlan: Identifiable, Equatable, Sendable {
    public let id: String
    public let plan: String

    public init(id: String, plan: String) {
        self.id = id
        self.plan = plan
    }
}

/// A question or plan waiting on the person; the host titles it.
public enum LocalPendingCard: Identifiable, Equatable, Sendable {
    case question(LocalPendingQuestion)
    case plan(LocalPendingPlan)

    public var id: String {
        switch self {
        case .question(let pending): return "question:\(pending.id)"
        case .plan(let pending): return "plan:\(pending.id)"
        }
    }
}

@MainActor
@Observable
final class LocalPendingInteractions {
    private(set) var cards: [LocalPendingCard] = []
    var selectedCardId: String?
    private(set) var credentials: [CredentialRequestState] = []

    var card: LocalPendingCard? {
        cards.first { $0.id == selectedCardId } ?? cards.first
    }

    func clear() {
        cards = []
        selectedCardId = nil
        credentials = []
    }

    func syncCredentials(_ pending: [LocalPendingCredential]) {
        credentials = pending.map { request in
            credentials.first { $0.id == request.toolCallId }
                ?? CredentialRequestState(
                    id: request.toolCallId,
                    credentialLabel: request.provider,
                    reason: request.reason
                )
        }
    }

    func dismissCredential(id: String) {
        credentials.removeAll { $0.id == id }
    }

    func failCredential(id: String, message: String) {
        guard let index = credentials.firstIndex(where: { $0.id == id }) else { return }
        credentials[index].fail(message)
    }

    func dismissQuestion(id: String) {
        cards.removeAll { $0.id == "question:\(id)" }
    }

    func dismissPlan(id: String) {
        cards.removeAll { $0.id == "plan:\(id)" }
    }

    private func enqueue(_ card: LocalPendingCard) {
        if let index = cards.firstIndex(where: { $0.id == card.id }) {
            cards[index] = card
        } else {
            cards.append(card)
        }
    }

    func observe(_ event: ProtocolEvent) {
        switch event.kind {
        case "userQuestionAsked":
            if let id = event.questionId, let items = event.questions {
                enqueue(.question(LocalPendingQuestion(
                    id: id,
                    questions: items.enumerated().map { entry in
                        LocalAskUserQuestion(
                            id: "\(id)-\(entry.offset)",
                            header: entry.element.header,
                            question: entry.element.question,
                            options: (entry.element.options ?? []).map { $0.label },
                            multiSelect: entry.element.multiSelect ?? false
                        )
                    }
                )))
            }
        case "userQuestionAnswered":
            if let id = event.questionId { dismissQuestion(id: id) }
        case "planPresented":
            if let id = event.planId { enqueue(.plan(LocalPendingPlan(id: id, plan: event.plan ?? ""))) }
        default:
            break
        }
    }

    func payload(flat answers: [String]) -> [String: Any] {
        var payload: [String: Any] = [:]
        for (index, answer) in answers.enumerated() { payload[String(index)] = answer }
        return payload
    }

    func payload(for answers: [LocalAskUserAnswer]) -> [String: Any] {
        var multiSelect: [String: Bool] = [:]
        for case .question(let pending) in cards {
            for item in pending.questions { multiSelect[item.id] = item.multiSelect }
        }
        var payload: [String: Any] = [:]
        for answer in answers {
            guard let tail = answer.questionId.split(separator: "-", omittingEmptySubsequences: false).last,
                  let index = Int(tail) else { continue }
            if let text = answer.freeText {
                payload[String(index)] = text
            } else if multiSelect[answer.questionId] == true {
                payload[String(index)] = answer.selectedOptions
            } else {
                payload[String(index)] = answer.selectedOptions.first ?? ""
            }
        }
        return payload
    }
}

/// What the person has picked or typed for a set of questions, and the answers it makes.
public struct AgentAskUserDraft: Equatable, Sendable {
    public private(set) var selections: [String: Set<String>] = [:]
    public var freeText: [String: String] = [:]

    public init() {}

    /// Picks or clears an option; a single-choice question keeps at most one.
    public mutating func toggle(_ option: String, for question: LocalAskUserQuestion) {
        var current = selections[question.id] ?? []
        if question.multiSelect {
            if current.contains(option) { current.remove(option) } else { current.insert(option) }
        } else {
            current = current.contains(option) ? [] : [option]
        }
        selections[question.id] = current
    }

    public func answersAll(_ questions: [LocalAskUserQuestion]) -> Bool {
        questions.allSatisfy { question in
            if question.options.isEmpty {
                let text = freeText[question.id] ?? ""
                return !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            }
            return !(selections[question.id]?.isEmpty ?? true)
        }
    }

    public func canSubmit(_ questions: [LocalAskUserQuestion], isSubmitting: Bool) -> Bool {
        answersAll(questions) && !isSubmitting
    }

    /// The answers to send; nil while a question is unanswered or a send is already under way.
    public func submission(
        for questions: [LocalAskUserQuestion], isSubmitting: Bool
    ) -> [LocalAskUserAnswer]? {
        guard canSubmit(questions, isSubmitting: isSubmitting) else { return nil }
        return answers(to: questions)
    }

    /// One answer per question, chosen options in the order the question lists them.
    public func answers(to questions: [LocalAskUserQuestion]) -> [LocalAskUserAnswer] {
        questions.map { question in
            if question.options.isEmpty {
                return LocalAskUserAnswer(
                    questionId: question.id,
                    selectedOptions: [],
                    freeText: freeText[question.id]
                )
            }
            let selected = selections[question.id] ?? []
            let ordered = question.options.filter { selected.contains($0) }
            return LocalAskUserAnswer(questionId: question.id, selectedOptions: ordered, freeText: nil)
        }
    }
}
#endif
