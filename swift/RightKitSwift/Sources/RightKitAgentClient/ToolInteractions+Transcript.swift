#if !os(watchOS)
import Foundation

extension TranscriptMessage {
    public func text(viewing index: Int?) -> String {
        guard let index, priorVersions.indices.contains(index) else { return text }
        return priorVersions[index].text
    }

    public func diff(viewing index: Int?) -> String? {
        guard let index, priorVersions.indices.contains(index) else { return diff }
        return priorVersions[index].diff
    }
}

extension ToolInteractions {
    /// The card for a transcript tool call, without the host's untrusted-context marker lines.
    public static func toolCall(_ activity: ToolActivity, untrustedContextTag: String) -> ToolCall {
        let status: ToolCallStatus
        switch activity.status {
        case .running: status = .running
        case .succeeded: status = .succeeded
        case let .failed(message): status = .failed(message)
        }
        return ToolCall(
            id: activity.id,
            name: activity.name,
            input: activity.input,
            output: activity.output.components(separatedBy: .newlines).filter {
                !$0.hasPrefix("<\(untrustedContextTag) ") && $0 != "</\(untrustedContextTag)>"
            }.joined(separator: "\n"),
            status: status
        )
    }

    public static func approvalState(
        _ interaction: ApprovalInteractionState,
        offersExecpolicyAmendment: Bool,
        exactTarget: (_ target: String) -> String
    ) -> ApprovalState {
        let pending: PendingInteraction
        switch interaction.kind {
        case .toolApproval:
            let reason = [interaction.effectFacts, interaction.effectTarget.map(exactTarget)]
                .compactMap { $0 }.joined(separator: "\n")
            pending = .approval(Approval(
                approvalId: interaction.id,
                jobId: interaction.id,
                threadId: interaction.id,
                kind: .commandExecution,
                requestMethod: "tool",
                createdAt: "",
                command: interaction.detail.isEmpty ? interaction.title : interaction.detail,
                reason: reason.isEmpty ? interaction.title : reason,
                proposedExecpolicyAmendment: offersExecpolicyAmendment ? interaction.proposedExecpolicyAmendment : nil,
                risk: RiskLevel(label: interaction.risk)
            ))
        case .question:
            pending = .question(QuestionRequest(
                id: interaction.id,
                questions: interaction.questions.map {
                    QuestionItem(id: $0.id, header: $0.header, question: $0.question)
                }
            ))
        case .plan:
            pending = .plan(PlanRequest(id: interaction.id, detail: interaction.detail))
        }

        var state = ApprovalState()
        state.current = pending
        switch interaction.status {
        case .pending:
            state.status = .pending
        case .submitting:
            state.isSubmitting = true
            state.status = .submitting
        case let .resolved(approved):
            state.status = .resolved(approved: approved)
        case let .failed(message):
            state.errorMessage = message
            state.status = .failed(message)
        case .stale:
            state.status = .stale
        }
        return state
    }
}

extension ToolInteractions.ApprovalResponseRequest {
    public var approvesTool: Bool {
        decision == .accept || decision == .acceptForSession || decision == .acceptWithExecpolicyAmendment
    }

    public var approvesPlan: Bool { decision == .accept }

    /// The amendment to apply, only when the user chose to approve with it.
    public var chosenExecPolicyAmendment: [String]? {
        decision == .acceptWithExecpolicyAmendment ? execPolicyAmendment : nil
    }
}

extension ToolInteractions.ApprovalState {
    /// One empty answer per question asked, at least one; none when no question is pending.
    public var blankAnswers: [String] {
        guard let request = currentQuestion else { return [] }
        return Array(repeating: "", count: max(request.questions.count, 1))
    }

    /// The typed answers to carry into `updated`: kept while the same request still asks the same questions and can
    /// still take them (waiting, being sent, or failed and open to a retry), blank otherwise.
    public func answerDrafts(_ typed: [String], carriedInto updated: Self) -> [String] {
        let blank = updated.blankAnswers
        guard let request = currentQuestion, request == updated.currentQuestion else { return blank }
        switch updated.status {
        case .pending, .submitting, .failed:
            return blank.indices.map { typed.indices.contains($0) ? typed[$0] : blank[$0] }
        case .submitted, .resolved, .stale:
            return blank
        }
    }
}

extension ToolInteractions {
    public static func hasAnswer(_ answers: [String]) -> Bool {
        answers.contains { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    /// Writes one answer. The next free slot is appended; an index past it is ignored.
    public static func setAnswer(_ value: String, at index: Int, in answers: inout [String]) {
        if answers.indices.contains(index) {
            answers[index] = value
        } else if index == answers.count {
            answers.append(value)
        }
    }
}
#endif
