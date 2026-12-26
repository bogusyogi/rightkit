#if !os(watchOS)
import Foundation

public struct LocalRuntimeWebSearchConfiguration: Encodable, Sendable {
    public var provider: String
    public var apiKey: String

    public init(provider: String, apiKey: String) {
        self.provider = provider
        self.apiKey = apiKey
    }
}

public struct LocalSessionBriefing: Decodable, Equatable, Sendable {
    public let recap: String
    public let suggestedFollowUp: String
    public let knowledgeBriefing: String
}

extension LocalSessionBriefing {
    /// The recap to show: the briefing's when there is a briefing, else the plain one; nil when blank.
    public static func shownRecap(_ briefing: LocalSessionBriefing?, fallback: String?) -> String? {
        guard let text = (briefing?.recap ?? fallback)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty
        else { return nil }
        return text
    }
}

public struct LocalGoalStatus: Decodable, Equatable, Sendable {
    public let goal: String
    public let state: String
    public let latestSummary: String?
    public let blockers: [String]
    public let auditCount: UInt32
    public let stopReason: String?
}

extension LocalGoalStatus {
    public var isStopped: Bool { state == "stopped" }
    public var canAudit: Bool { state != "auditing" && !isStopped }

    public func canStartAudit(whileAuditing isInFlight: Bool) -> Bool { canAudit && !isInFlight }
}

public struct LocalRuntimeMCPConfiguration: Encodable, Sendable {
    public var name: String
    public var endpoint: String
    public var accessToken: String?

    public init(name: String, endpoint: String, accessToken: String? = nil) {
        self.name = name
        self.endpoint = endpoint
        self.accessToken = accessToken
    }
}
#endif
