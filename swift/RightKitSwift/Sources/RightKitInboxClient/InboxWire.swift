import Foundation
import RightKitPresentation

public struct InboxAction: Decodable, Sendable, Identifiable {
    public let id: String
    public let label: String
    public let approval: String
    public let done: Bool
}

public struct InboxItem: Decodable, Sendable, Identifiable {
    public let id: String
    public let finding: String
    public let rule: String
    public let state: String
    public let urgent: Bool
    public let confidence: String?
    public let createdAt: Int64
    public let snoozeUntil: Int64?
    public let expiresAt: Int64?
    public let evidenceCount: Int
    public let actions: [InboxAction]

    public var standing: InboxStanding { InboxStanding(state) }
    public var live: Bool { standing.live }
    /// The actions not yet taken.
    public var openActions: [InboxAction] { actions.filter { !$0.done } }
    public var doneActions: [InboxAction] { actions.filter(\.done) }
    /// Whether an action still open sends or changes something only after the owner signs.
    public var needsSignedApproval: Bool { openActions.contains { $0.approval == "signed" } }
}

public struct InboxList: Decodable, Sendable {
    public let items: [InboxItem]
    public let count: Int
    public let truncated: Bool
}

public struct AssistStatus: Decodable, Sendable {
    public let enabled: Bool
    public let ready: Bool
    public let built: Bool
    public let lastPollAt: Int64
    public let lastOkAt: Int64
    public let lastError: String?
    public let pausedUntil: Int64?
    public let modelCallsMax: Int?
}

public struct ScheduleRow: Decodable, Sendable, Identifiable {
    public let id: String
    public let label: String
    public let misfire: String
    public let nextRuns: [Int64]
    public let digest: String
    public let confirmed: Bool
    /// The host's words for what the schedule runs. A card that asks for confirmation shows it.
    public let action: String?
}

extension ScheduleRow {
    /// Nil for a policy this client does not know.
    public var misfirePolicy: ScheduleMisfire? { ScheduleMisfire(rawValue: misfire) }
}

public struct ScheduleList: Decodable, Sendable {
    public let schedules: [ScheduleRow]
}

public struct RuleExamples: Decodable, Sendable {
    public let allow: String
    public let ask: String
    public let deny: String
}

public struct RuleRow: Decodable, Sendable, Identifiable {
    public let id: String
    public let revision: Int
    public let sentence: String
    public let enabled: Bool
    public let active: Bool
    public let examples: RuleExamples?
}

public struct RuleList: Decodable, Sendable {
    public let rules: [RuleRow]
    public let logOnly: [String]?
}

public struct OwnerAddresses: Decodable, Sendable {
    public let addresses: [String]
}

public struct InboxListParams: Encodable, Sendable {
    public let state: String
    public let limit: Int

    public init(state: String, limit: Int) {
        self.state = state
        self.limit = limit
    }
}

public struct InboxIdParams: Encodable, Sendable {
    public let id: String

    public init(id: String) {
        self.id = id
    }
}

public struct InboxSnoozeParams: Encodable, Sendable {
    public let id: String
    public let forSeconds: Int

    public init(id: String, forSeconds: Int) {
        self.id = id
        self.forSeconds = forSeconds
    }
}

public struct InboxActParams: Encodable, Sendable {
    public let id: String
    public let action: String

    public init(id: String, action: String) {
        self.id = id
        self.action = action
    }
}

public struct ScheduleConfirmParams: Encodable, Sendable {
    public let id: String
    public let digest: String

    public init(id: String, digest: String) {
        self.id = id
        self.digest = digest
    }
}

public struct RuleApproveParams: Encodable, Sendable {
    public let id: String
    public let revision: Int
    public let logOnly: Bool

    public init(id: String, revision: Int, logOnly: Bool) {
        self.id = id
        self.revision = revision
        self.logOnly = logOnly
    }
}

public struct OwnerAddressParams: Encodable, Sendable {
    public let address: String

    public init(address: String) {
        self.address = address
    }
}
