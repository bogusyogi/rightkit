#if !os(watchOS)
import Foundation

public extension ToolInteractions {
    /// Errors the reducer writes into the state.
    struct ApprovalMessages: Equatable, Sendable {
        public var submitFailed = "Unable to submit response"
        public var missingApprovalID = "Approval request is missing approvalId. Retry or refresh the thread."
        public var emptyAnswer = "Enter an answer before sending."

        public init() {}
    }

    struct ApprovalResponseRequest: Equatable, Sendable {
        public let kind: InteractionKind
        public let id: String
        public let jobId: String?
        public let decision: ApprovalDecision?
        public let answers: [String]
        public let execPolicyAmendment: [String]?
        public let declineReason: String?

        public init(
            kind: InteractionKind,
            id: String,
            jobId: String? = nil,
            decision: ApprovalDecision? = nil,
            answers: [String] = [],
            execPolicyAmendment: [String]? = nil,
            declineReason: String? = nil
        ) {
            self.kind = kind
            self.id = id
            self.jobId = jobId
            self.decision = decision
            self.answers = answers
            self.execPolicyAmendment = execPolicyAmendment
            self.declineReason = declineReason
        }

        public static func approval(
            _ approval: Approval,
            decision: ApprovalDecision,
            declineReason: String?
        ) -> Self {
            Self(
                kind: .toolApproval,
                id: approval.approvalId,
                jobId: approval.jobId,
                decision: decision,
                execPolicyAmendment: decision.requiresAmendment ? approval.proposedExecpolicyAmendment : nil,
                declineReason: decision == .decline ? declineReason : nil
            )
        }

        public static func question(_ request: QuestionRequest, answers: [String]) -> Self {
            Self(kind: .question, id: request.id, answers: answers)
        }

        public static func plan(_ request: PlanRequest, approved: Bool) -> Self {
            Self(
                kind: .plan,
                id: request.id,
                decision: approved ? .accept : .decline
            )
        }
    }

    enum ApprovalSubmissionResult: Equatable, Sendable {
        case success(ApprovalResponse)
        case failure(String)
    }



    struct ApprovalState: Equatable, Sendable {
        public var current: PendingInteraction?
        public var isSubmitting: Bool
        public var errorMessage: String?
        public var submittedDecision: ApprovalDecision?
        public var declineReasonInput: String
        public var answerInput: String
        public var status: InteractionStatus
        public var messages: ApprovalMessages

        public init(messages: ApprovalMessages = ApprovalMessages()) {
            self.messages = messages
            current = nil
            isSubmitting = false
            errorMessage = nil
            submittedDecision = nil
            declineReasonInput = ""
            answerInput = ""
            status = .pending
        }

        public var isPresented: Bool {
            current != nil
        }

        public var currentApproval: Approval? {
            guard case .approval(let approval) = current else { return nil }
            return approval
        }

        public var currentQuestion: QuestionRequest? {
            guard case .question(let request) = current else { return nil }
            return request
        }

        public var currentPlan: PlanRequest? {
            guard case .plan(let request) = current else { return nil }
            return request
        }

        public func canSubmitAnswers(_ answers: [String]) -> Bool {
            canSubmit && ToolInteractions.hasAnswer(answers)
        }

        public var canSubmit: Bool {
            switch status {
            case .pending: return current != nil && !isSubmitting
            case .failed: return current != nil && !isSubmitting
            case .submitting, .submitted, .resolved, .stale: return false
            }
        }
    }

    enum ApprovalAction: Equatable, Sendable {
        case present(PendingInteraction)
        case dismiss
        case declineReasonChanged(String)
        case answerChanged(String)
        case submitTapped(ApprovalDecision)
        case submitQuestion([String])
        case submitPlan(Bool)
        case submitResponse(ApprovalSubmissionResult)
        case resolutionReceived(id: String, approved: Bool)
        case markStale(id: String)
        case clearError
    }

    enum ApprovalFeature {

        @discardableResult
        public static func reduce(
            _ state: inout ApprovalState,
            _ action: ApprovalAction
        ) -> ApprovalResponseRequest? {
            ApprovalReducer.reduce(&state, action)
        }
    }

    enum ApprovalReducer {
        @discardableResult
        public static func reduce(
            _ state: inout ApprovalState,
            _ action: ApprovalAction
        ) -> ApprovalResponseRequest? {
            switch action {
            case .present(let interaction):
                present(interaction, in: &state)
                return nil

            case .dismiss:
                state = ApprovalState(messages: state.messages)
                return nil

            case .declineReasonChanged(let value):
                state.declineReasonInput = value
                return nil

            case .answerChanged(let value):
                state.answerInput = value
                return nil

            case .submitTapped(let decision):
                return submitApproval(decision, in: &state)

            case .submitQuestion(let answers):
                return submitQuestion(answers, in: &state)

            case .submitPlan(let approved):
                return submitPlan(approved, in: &state)

            case .submitResponse(.success):
                state.isSubmitting = false
                state.status = .submitted
                return nil

            case .submitResponse(.failure(let message)):
                let detail = message.trimmingCharacters(in: .whitespacesAndNewlines)
                let resolved = detail.isEmpty ? state.messages.submitFailed : detail
                state.isSubmitting = false
                state.errorMessage = resolved
                state.status = .failed(resolved)
                return nil

            case .resolutionReceived(let id, let approved):
                guard state.current?.id == id else { return nil }
                state.isSubmitting = false
                state.errorMessage = nil
                state.status = .resolved(approved: approved)
                return nil

            case .markStale(let id):
                guard state.current?.id == id else { return nil }
                state.isSubmitting = false
                state.status = .stale
                return nil

            case .clearError:
                state.errorMessage = nil
                if case .failed = state.status { state.status = .pending }
                return nil
            }
        }

        private static func present(_ interaction: PendingInteraction, in state: inout ApprovalState) {
            state.current = interaction
            state.isSubmitting = false
            state.errorMessage = nil
            state.submittedDecision = nil
            state.declineReasonInput = ""
            state.answerInput = ""
            state.status = .pending
        }

        private static func submitApproval(
            _ decision: ApprovalDecision,
            in state: inout ApprovalState
        ) -> ApprovalResponseRequest? {
            guard case .approval(let approval) = state.current,
                  state.canSubmit else { return nil }
            let approvalId = approval.approvalId.trimmingCharacters(
                in: .whitespacesAndNewlines
            )
            guard !approvalId.isEmpty else {
                state.errorMessage = state.messages.missingApprovalID
                state.status = .failed(state.messages.missingApprovalID)
                return nil
            }
            state.isSubmitting = true
            state.errorMessage = nil
            state.submittedDecision = decision
            state.status = .submitting
            let declineReason = state.declineReasonInput.trimmingCharacters(
                in: .whitespacesAndNewlines
            )
            return ApprovalResponseRequest(
                kind: .toolApproval,
                id: approvalId,
                jobId: approval.jobId,
                decision: decision,
                execPolicyAmendment: decision.requiresAmendment ? approval.proposedExecpolicyAmendment : nil,
                declineReason: decision == .decline && !declineReason.isEmpty
                    ? declineReason : nil
            )
        }

        private static func submitQuestion(
            _ answers: [String],
            in state: inout ApprovalState
        ) -> ApprovalResponseRequest? {
            guard case .question(let request) = state.current,
                  state.canSubmit else { return nil }
            let trimmed = answers.map {
                $0.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            guard trimmed.contains(where: { !$0.isEmpty }) else {
                state.errorMessage = state.messages.emptyAnswer
                return nil
            }
            state.answerInput = trimmed.joined(separator: "\n")
            state.isSubmitting = true
            state.errorMessage = nil
            state.status = .submitting
            return .question(request, answers: trimmed)
        }

        private static func submitPlan(
            _ approved: Bool,
            in state: inout ApprovalState
        ) -> ApprovalResponseRequest? {
            guard case .plan(let request) = state.current,
                  state.canSubmit else { return nil }
            state.isSubmitting = true
            state.errorMessage = nil
            state.submittedDecision = approved ? .accept : .decline
            state.status = .submitting
            return .plan(request, approved: approved)
        }
    }
}
#endif
