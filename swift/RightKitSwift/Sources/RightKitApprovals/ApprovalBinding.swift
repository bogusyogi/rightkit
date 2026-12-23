import Foundation

public struct ApprovalBinding: Equatable, Sendable {
    public let approvalId: String
    public let sessionId: String
    public let workspaceId: String
    public let kind: String
    public let effectDigest: String
    public let destination: String
    public let revision: UInt64
    public let expiresMs: UInt64
    public let displayDigest: String
}

public struct ApprovalDisplay: Equatable, Sendable {
    public let summary: String
    public let command: String?
    public let diff: String?
    public let byReference: Bool

    public var promptReason: String {
        let firstLine = (command ?? summary).split(whereSeparator: \.isNewline).first.map(String.init) ?? summary
        let clipped = firstLine.count > 120 ? String(firstLine.prefix(120)) + "..." : firstLine
        return "Approve on your computer: \(clipped)"
    }
}

public enum ApprovalRefusal: Error, Equatable, LocalizedError, Sendable {
    case unbound
    case notWaiting
    case expired
    case displayTooLarge
    case offline

    public var errorDescription: String? {
        switch self {
        case .unbound:
            return "The computer did not send what is needed to check this approval. Nothing was approved."
        case .notWaiting:
            return "This request is no longer waiting on the computer. Nothing was approved."
        case .expired:
            return "This approval expired. Nothing ran."
        case .displayTooLarge:
            return "The command or diff is too large to show in full here. Nothing was approved. Review it on the computer."
        case .offline:
            return "This iPhone is not connected to the computer. You can read, but not approve, until it is."
        }
    }
}

public struct PendingApprovalCard: Decodable, Sendable {
    public struct Display: Decodable, Sendable {
        public let summary: String?
        public let command: String?
        public let diff: String?
        public let digest: String?
        public let byReference: Bool?
    }

    public let toolCallId: String?
    public let planId: String?
    public let approvalId: String?
    public let sessionId: String?
    public let workspaceId: String?
    public let kind: String?
    public let effectDigest: String?
    public let destination: String?
    public let revision: UInt64?
    public let expiresMs: UInt64?
    public let display: Display?

    public func matches(toolCallId id: String) -> Bool { toolCallId == id }

    public func matches(planId id: String) -> Bool { planId == id }

    public func binding(session fallbackSession: String) throws -> ApprovalBinding {
        guard let approvalId, !approvalId.isEmpty,
              let workspaceId, !workspaceId.isEmpty,
              let kind, !kind.isEmpty,
              let effectDigest, !effectDigest.isEmpty,
              let destination,
              let revision,
              let expiresMs,
              let digest = display?.digest, !digest.isEmpty
        else { throw ApprovalRefusal.unbound }
        if display?.byReference == true { throw ApprovalRefusal.displayTooLarge }
        return ApprovalBinding(
            approvalId: approvalId,
            sessionId: sessionId ?? fallbackSession,
            workspaceId: workspaceId,
            kind: kind,
            effectDigest: effectDigest,
            destination: destination,
            revision: revision,
            expiresMs: expiresMs,
            displayDigest: digest
        )
    }

    public var shown: ApprovalDisplay {
        ApprovalDisplay(
            summary: display?.summary ?? "",
            command: display?.command,
            diff: display?.diff,
            byReference: display?.byReference ?? false
        )
    }
}

public struct PendingReply: Decodable, Sendable {
    public let approvals: [PendingApprovalCard]
    public let plans: [PendingApprovalCard]

    private enum CodingKeys: String, CodingKey { case approvals, plans }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        approvals = try container.decodeIfPresent([PendingApprovalCard].self, forKey: .approvals) ?? []
        plans = try container.decodeIfPresent([PendingApprovalCard].self, forKey: .plans) ?? []
    }
}
