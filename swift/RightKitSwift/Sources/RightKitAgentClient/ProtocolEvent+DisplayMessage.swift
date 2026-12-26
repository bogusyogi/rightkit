#if !os(watchOS)
import Foundation

/// Words for transcript rows projected from protocol events.
public struct DisplayMessageLabels: Sendable {
    public var toolResult = "Tool result"
    public var unknownRisk = "risk"
    /// Format with scope text, spent, ceiling and hint text.
    public var budgetExceededFormat = "Budget exceeded%@: $%.4f of $%.4f%@"
    public var deferredWorkResolved = "Deferred work resolved"
    public var asyncInboxMessage = "Async inbox message"
    public var repeatedToolCall = "Repeated tool call"
    public var runtimeObservation = "Runtime observation"
    public var toolApprovalResolved: @Sendable (_ approved: Bool, _ id: String) -> String = {
        "\($0 ? "Approved" : "Skipped") tool call \($1)"
    }
    public var verification: @Sendable (_ passed: Bool, _ summary: String) -> String = {
        "\($0 ? "Verification passed" : "Verification failed"): \($1)"
    }
    public var sessionCompacted: @Sendable (_ summary: String) -> String = { "Session compacted: \($0)" }
    public var interrupted: @Sendable (_ reason: String) -> String = { "Interrupted: \($0)" }
    public var check: @Sendable (_ passed: Bool, _ command: String) -> String = {
        "Check \($0 ? "passed" : "failed"): \($1)"
    }
    public var goalProgress: @Sendable (_ status: String, _ tokens: Int) -> String = {
        "Goal \($0): \($1) token(s) used"
    }
    public var subAgentStarted: @Sendable (_ role: String, _ task: String) -> String = {
        "Sub-agent started: \($0) — \($1)"
    }
    public var subAgentCompleted: @Sendable (_ role: String, _ summary: String) -> String = {
        "Sub-agent \($0) completed: \($1)"
    }
    public var subAgentCancelled: @Sendable (_ role: String, _ by: String) -> String = {
        "Sub-agent \($0) cancelled by \($1)"
    }
    public var questionAnswered: @Sendable (_ id: String) -> String = { "Question answered: \($0)" }

    public init() {}
}

extension ProtocolEvent {
    public func displayMessage(labels: DisplayMessageLabels = DisplayMessageLabels()) -> DisplayEventMessage? {
        switch kind {
        case "sessionStarted", "sessionTitleUpdated", "sessionContextFolded",
             "selfReviewProposalReceived", "assistantDelta", "usageUpdated",
             "dispatchDecided", "modelRouteDecision", "userMessageSubmitted",
             "sessionTurnFinished":
            return nil
        case "assistantMessageCompleted":
            guard let content = message?.content, !content.isEmpty else { return nil }
            return DisplayEventMessage(role: .assistant, text: content, toolCallId: nil)
        case "toolCallStarted", "toolApprovalResolved", "toolResultAdded":
            return toolCallDisplayMessage(labels)
        case "toolApprovalRequested":
            return toolApprovalDisplayMessage(labels)
        case "verificationFinished", "sessionCompacted", "runInterrupted", "runFailed",
             "budgetExceeded", "checkRunCompleted", "goalProgressUpdated":
            return runDisplayMessage(labels)
        case "subAgentSpawned", "subAgentCompleted", "subAgentCancelled":
            return subAgentDisplayMessage(labels)
        case "userQuestionAsked", "userQuestionAnswered", "planPresented":
            return interactionDisplayMessage(labels)
        case "orchestrationObservationRecorded":
            return observationDisplayMessage(labels)
        default:
            return nil
        }
    }

    private func toolCallDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "toolCallStarted":
            guard let call else { return nil }
            return DisplayEventMessage(
                role: .tool,
                text: call.name,
                toolCallId: call.id,
                toolActivity: ToolActivity(
                    id: call.id,
                    name: call.name,
                    input: call.argumentsJson ?? "",
                    status: .running
                )
            )
        case "toolApprovalResolved":
            let ok = approved ?? false
            return DisplayEventMessage(
                role: .tool,
                text: labels.toolApprovalResolved(ok, toolCallId ?? ""),
                toolCallId: toolCallId,
                interaction: toolCallId.map {
                    ApprovalInteractionState.resolved(
                        kind: .toolApproval, id: $0, approved: ok
                    )
                }
            )
        case "toolResultAdded":
            return DisplayEventMessage(
                role: result?.isError == true ? .error : .tool,
                text: result?.content ?? result?.summary ?? labels.toolResult,
                toolCallId: toolCallId
            )
        default:
            return nil
        }
    }

    private func toolApprovalDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "toolApprovalRequested":
            guard let call else { return nil }
            if let change = proposedChange, looksLikeUnifiedDiff(change) {
                return DisplayEventMessage(
                    role: .approval,
                    text: "\(call.name) (\(riskLabel ?? labels.unknownRisk))",
                    toolCallId: call.id,
                    diff: change,
                    interaction: ApprovalInteractionState.toolApproval(
                        id: call.id,
                        title: call.name,
                        risk: riskLabel,
                        detail: change,
                        effectTarget: effects.flatMap { $0.changes.isEmpty ? nil : $0.changes.joined(separator: ", ") },
                        effectFacts: effects?.factsText, proposedExecpolicyAmendment: call.shellAmendment
                    )
                )
            }
            let change = proposedChange.map { "\n\($0)" } ?? ""
            return DisplayEventMessage(
                role: .approval,
                text: "\(call.name) (\(riskLabel ?? labels.unknownRisk))\(change)",
                toolCallId: call.id,
                interaction: ApprovalInteractionState.toolApproval(
                    id: call.id,
                    title: call.name,
                    risk: riskLabel,
                    detail: proposedChange ?? call.argumentsJson,
                    effectTarget: effects.flatMap { $0.changes.isEmpty ? nil : $0.changes.joined(separator: ", ") },
                    effectFacts: effects?.factsText, proposedExecpolicyAmendment: call.shellAmendment
                )
            )
        default:
            return nil
        }
    }

    private func runDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "verificationFinished":
            let ok = passed ?? false
            return DisplayEventMessage(
                role: ok ? .tool : .error,
                text: labels.verification(ok, summary ?? ""),
                toolCallId: nil
            )
        case "sessionCompacted":
            return DisplayEventMessage(role: .tool, text: labels.sessionCompacted(summary ?? ""), toolCallId: nil)
        case "runInterrupted":
            return DisplayEventMessage(
                role: .error,
                text: labels.interrupted(reason ?? "").trimmingCharacters(in: .whitespaces),
                toolCallId: nil
            )
        case "runFailed":
            let parts = [error, hint].compactMap { $0 }.filter { !$0.isEmpty }
            return DisplayEventMessage(role: .error, text: parts.joined(separator: "\n"), toolCallId: nil)
        case "budgetExceeded":
            let scopeText = scope.map { " (\($0))" } ?? ""
            let hintText = hint.map { "\n\($0)" } ?? ""
            return DisplayEventMessage(
                role: .error,
                text: String(
                    format: labels.budgetExceededFormat,
                    scopeText, currentUsd ?? 0, ceilingUsd ?? 0, hintText
                ),
                toolCallId: nil
            )
        case "checkRunCompleted":
            let ok = passed ?? false
            return DisplayEventMessage(
                role: ok ? .tool : .error,
                text: labels.check(ok, command ?? ""),
                toolCallId: nil
            )
        case "goalProgressUpdated":
            return DisplayEventMessage(
                role: .tool,
                text: labels.goalProgress(status ?? "", tokensUsed ?? 0),
                toolCallId: goalId
            )
        default:
            return nil
        }
    }

    private func subAgentDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "subAgentSpawned":
            return DisplayEventMessage(
                role: .tool,
                text: labels.subAgentStarted(role ?? "", taskTitle ?? ""),
                toolCallId: subSessionId
            )
        case "subAgentCompleted":
            let ok = success ?? false
            return DisplayEventMessage(
                role: ok ? .tool : .error,
                text: labels.subAgentCompleted(role ?? "", summary ?? ""),
                toolCallId: subSessionId
            )
        case "subAgentCancelled":
            return DisplayEventMessage(
                role: .error,
                text: labels.subAgentCancelled(role ?? "", cancelledBy ?? ""),
                toolCallId: subSessionId
            )
        default:
            return nil
        }
    }

    private func interactionDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "userQuestionAsked":
            let joined = (questions ?? []).map { item -> String in
                if let h = item.header { return "\(h): \(item.question)" }
                return item.question
            }.joined(separator: "\n")
            return DisplayEventMessage(
                role: .approval,
                text: joined,
                toolCallId: questionId,
                interaction: questionId.map {
                    ApprovalInteractionState.question(id: $0, questions: questions ?? [])
                }
            )
        case "userQuestionAnswered":
            return DisplayEventMessage(
                role: .tool,
                text: labels.questionAnswered(questionId ?? ""),
                toolCallId: questionId,
                interaction: questionId.map {
                    ApprovalInteractionState.resolved(kind: .question, id: $0, approved: true)
                }
            )
        case "planPresented":
            return DisplayEventMessage(
                role: .approval,
                text: plan ?? "",
                toolCallId: planId,
                interaction: planId.map {
                    ApprovalInteractionState.plan(id: $0, detail: plan ?? "")
                }
            )
        default:
            return nil
        }
    }

    private func observationDisplayMessage(_ labels: DisplayMessageLabels) -> DisplayEventMessage? {
        switch kind {
        case "orchestrationObservationRecorded":
            guard let observation else { return nil }
            let label: String
            switch observation.kind {
            case "deferred_tool_resolution":
                label = labels.deferredWorkResolved
            case "async_inbox_message":
                label = labels.asyncInboxMessage
            case "repeated_tool_call":
                label = labels.repeatedToolCall
            default:
                label = labels.runtimeObservation
            }
            let detail = observation.summary.isEmpty ? observation.kind : observation.summary
            return DisplayEventMessage(
                role: .tool,
                text: "\(label): \(detail)",
                toolCallId: observation.fields["toolCallId"]
            )
        default:
            return nil
        }
    }
}
#endif
