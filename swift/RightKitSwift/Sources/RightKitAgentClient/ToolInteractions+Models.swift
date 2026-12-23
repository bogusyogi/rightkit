import Foundation

public extension ToolInteractions {
    enum ApprovalKind: String, Codable, Sendable {
        case commandExecution = "command_execution"
        case fileChange = "file_change"

    }

    enum ApprovalDecision: String, Codable, Sendable {
        case accept
        case acceptForSession = "accept_for_session"
        case acceptWithExecpolicyAmendment = "accept_with_execpolicy_amendment"
        case decline
        case cancel


        public var requiresAmendment: Bool {
            self == .acceptWithExecpolicyAmendment
        }
    }

    enum RiskLevel: Int, Codable, Sendable {
        case low = 0
        case medium = 1
        case high = 2

    }

    struct Approval: Identifiable, Codable, Equatable, Sendable {
        public let approvalId: String
        public let jobId: String
        public let threadId: String
        public let turnId: String?
        public let itemId: String?
        public let kind: ApprovalKind
        public let requestMethod: String
        public let createdAt: String
        public var command: String?
        public var cwd: String?
        public var commandActions: [String]?
        public var reason: String?
        public var grantRoot: Bool?
        public var proposedExecpolicyAmendment: [String]?

        public var id: String { approvalId }

        public init(
            approvalId: String,
            jobId: String,
            threadId: String,
            turnId: String? = nil,
            itemId: String? = nil,
            kind: ApprovalKind,
            requestMethod: String,
            createdAt: String,
            command: String? = nil,
            cwd: String? = nil,
            commandActions: [String]? = nil,
            reason: String? = nil,
            grantRoot: Bool? = nil,
            proposedExecpolicyAmendment: [String]? = nil
        ) {
            self.approvalId = approvalId
            self.jobId = jobId
            self.threadId = threadId
            self.turnId = turnId
            self.itemId = itemId
            self.kind = kind
            self.requestMethod = requestMethod
            self.createdAt = createdAt
            self.command = command
            self.cwd = cwd
            self.commandActions = commandActions
            self.reason = reason
            self.grantRoot = grantRoot
            self.proposedExecpolicyAmendment = proposedExecpolicyAmendment
        }

        public init?(payload: [String: Any], fallbackJobId: String) {
            guard
                let approvalId = Self.nonEmptyString(in: payload, keys: ["approvalId", "approval_id"]),
                let threadId = Self.nonEmptyString(in: payload, keys: ["threadId", "thread_id"]),
                let kindRaw = Self.nonEmptyString(in: payload, keys: ["kind"]),
                let kind = ApprovalKind(rawValue: kindRaw),
                let requestMethod = Self.nonEmptyString(
                    in: payload, keys: ["requestMethod", "request_method"]
                ),
                let createdAt = Self.nonEmptyString(
                    in: payload, keys: ["createdAt", "created_at"]
                )
            else {
                return nil
            }

            self.init(
                approvalId: approvalId,
                jobId: Self.nonEmptyString(in: payload, keys: ["jobId", "job_id"])
                    ?? fallbackJobId,
                threadId: threadId,
                turnId: Self.nonEmptyString(in: payload, keys: ["turnId", "turn_id"]),
                itemId: Self.nonEmptyString(in: payload, keys: ["itemId", "item_id"]),
                kind: kind,
                requestMethod: requestMethod,
                createdAt: createdAt,
                command: Self.nonEmptyString(in: payload, keys: ["command"]),
                cwd: Self.nonEmptyString(in: payload, keys: ["cwd"]),
                commandActions: Self.stringArray(
                    in: payload, keys: ["commandActions", "command_actions"]
                ),
                reason: Self.nonEmptyString(in: payload, keys: ["reason"]),
                grantRoot: Self.bool(in: payload, keys: ["grantRoot", "grant_root"]),
                proposedExecpolicyAmendment: Self.stringArray(
                    in: payload,
                    keys: ["proposedExecpolicyAmendment", "proposed_execpolicy_amendment"]
                )
            )
        }

        public var riskLevel: RiskLevel {
            guard let command else { return .low }
            let lowerCommand = command.lowercased()

            let highRiskPatterns = [
                "rm -rf", "rm -r", "sudo ", "chmod 777", "dd if=", "> /dev/", "mkfs",
                "fdisk", "shutdown", "reboot", "init 0", "kill -9"
            ]
            if highRiskPatterns.contains(where: { lowerCommand.contains($0) }) {
                return .high
            }

            let mediumRiskPatterns = [
                "git push", "git push --force", "npm publish", "cargo publish", "pip upload",
                "docker push", "git reset --hard", "git clean -fd", ":(){ :|:& };:"
            ]
            if mediumRiskPatterns.contains(where: { lowerCommand.contains($0) }) {
                return .medium
            }

            if let cwd {
                let criticalPaths = ["/etc", "/usr", "/bin", "/sbin", "/System"]
                if criticalPaths.contains(where: { cwd.hasPrefix($0) }) {
                    return .high
                }
            }
            return .low
        }

        public var isHighRisk: Bool {
            riskLevel == .high
        }

        public var formattedCommand: String {
            guard let command else { return "" }
            return command
        }

        private static func nonEmptyString(
            in payload: [String: Any], keys: [String]
        ) -> String? {
            for key in keys {
                guard let value = payload[key] as? String else { continue }
                let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { return trimmed }
            }
            return nil
        }

        private static func bool(in payload: [String: Any], keys: [String]) -> Bool? {
            for key in keys {
                if let value = payload[key] as? Bool { return value }
                if let value = payload[key] as? NSNumber { return value.boolValue }
            }
            return nil
        }

        private static func stringArray(
            in payload: [String: Any], keys: [String]
        ) -> [String]? {
            for key in keys {
                guard let values = payload[key] as? [Any] else { continue }
                let result = values
                    .compactMap { $0 as? String }
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { !$0.isEmpty }
                if !result.isEmpty { return result }
            }
            return nil
        }
    }

    struct QuestionItem: Codable, Equatable, Sendable, Identifiable {
        public let id: String
        public let header: String?
        public let question: String

        public init(id: String, header: String? = nil, question: String) {
            self.id = id
            self.header = header
            self.question = question
        }
    }

    struct QuestionRequest: Equatable, Sendable, Identifiable {
        public let id: String
        public let questions: [QuestionItem]

        public init(id: String, questions: [QuestionItem]) {
            self.id = id
            self.questions = questions
        }
    }

    struct PlanRequest: Equatable, Sendable, Identifiable {
        public let id: String
        public let detail: String

        public init(id: String, detail: String) {
            self.id = id
            self.detail = detail
        }
    }

    enum InteractionKind: String, Codable, Sendable {
        case toolApproval
        case question
        case plan

    }

    enum PendingInteraction: Equatable, Sendable {
        case approval(Approval)
        case question(QuestionRequest)
        case plan(PlanRequest)

        public var id: String {
            switch self {
            case .approval(let approval): return approval.approvalId
            case .question(let request): return request.id
            case .plan(let request): return request.id
            }
        }

        public var kind: InteractionKind {
            switch self {
            case .approval: return .toolApproval
            case .question: return .question
            case .plan: return .plan
            }
        }
    }

    enum InteractionStatus: Equatable, Codable, Sendable {
        case pending
        case submitting
        case submitted
        case resolved(approved: Bool)
        case failed(String)
        case stale


        public var isTerminal: Bool {
            switch self {
            case .resolved, .stale: return true
            case .pending, .submitting, .submitted, .failed: return false
            }
        }
    }

    struct ApprovalResponse: Codable, Equatable, Sendable {
        public let approvalId: String
        public let status: String
        public let decision: String?

        public init(approvalId: String, status: String, decision: String? = nil) {
            self.approvalId = approvalId
            self.status = status
            self.decision = decision
        }
    }
}
