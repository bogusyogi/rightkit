import Foundation

public enum UsageFidelity: String, Codable, Equatable, Sendable {
    case official
    case derived
    case manual

    public var qualifier: String { self == .official ? "" : "~" }
}

public struct UsageMoneyBreakdown: Codable, Equatable, Sendable {
    public let currency: String
    public let spent: Double
    public let remaining: Double

    public init(currency: String, spent: Double, remaining: Double) {
        self.currency = currency
        self.spent = spent
        self.remaining = remaining
    }

    public var funded: Double { spent + remaining }

    public var spentFraction: Double {
        guard funded > 0 else { return 0 }
        return min(max(spent / funded, 0), 1)
    }
}

public enum UsageStatus: Equatable, Sendable {
    case ok
    case stale(since: Date)
    case needsAuth
    case signedOutByOwner
    case accessDenied
    case unsupported(String)
    case error(String)

    public var isStale: Bool { if case .stale = self { return true }; return false }

    public var staleSince: Date? { if case .stale(let since) = self { return since }; return nil }
}

public enum UsageBand: String, Codable, Equatable, Sendable {
    case ample
    case watch
    case critical
    case exhausted
}

/// One row of a reading. The coding keys are a saved format.
public struct UsageLimitWindow: Identifiable, Codable, Equatable, Sendable {
    public let id: String
    public let group: String?
    public let label: String
    public let usedFraction: Double?
    public let remaining: Int?
    public let used: Int?
    public let detail: String?
    public let money: UsageMoneyBreakdown?
    public let usedText: String?
    public let resetsAt: Date?

    public let duration: TimeInterval?
    public var bandOverride: UsageBand? = nil
    public var prefersUsedText: Bool = false
    public var trailingText: String? = nil

    public init(id: String, group: String? = nil, label: String, usedFraction: Double? = nil,
                remaining: Int? = nil, used: Int? = nil, usedText: String? = nil, detail: String? = nil,
                money: UsageMoneyBreakdown? = nil, resetsAt: Date? = nil,
                duration: TimeInterval? = nil, bandOverride: UsageBand? = nil,
                prefersUsedText: Bool = false) {
        self.id = id
        self.group = group
        self.label = label
        self.usedFraction = usedFraction
        self.remaining = remaining
        self.used = used
        self.usedText = usedText
        self.detail = detail
        self.money = money
        self.resetsAt = resetsAt
        self.duration = duration
        self.bandOverride = bandOverride
        self.prefersUsedText = prefersUsedText
    }

    private enum CodingKeys: String, CodingKey {
        case id, group, label, usedFraction, remaining, used, detail, money, usedText, resetsAt, duration, bandOverride, prefersUsedText
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(String.self, forKey: .id)
        self.group = try container.decodeIfPresent(String.self, forKey: .group)
        self.label = try container.decode(String.self, forKey: .label)
        self.usedFraction = try container.decodeIfPresent(Double.self, forKey: .usedFraction)
        self.remaining = try container.decodeIfPresent(Int.self, forKey: .remaining)
        self.used = try container.decodeIfPresent(Int.self, forKey: .used)
        self.detail = try container.decodeIfPresent(String.self, forKey: .detail)
        self.money = try container.decodeIfPresent(UsageMoneyBreakdown.self, forKey: .money)
        self.usedText = try container.decodeIfPresent(String.self, forKey: .usedText)
        self.resetsAt = try container.decodeIfPresent(Date.self, forKey: .resetsAt)
        self.duration = try container.decodeIfPresent(TimeInterval.self, forKey: .duration)
        self.bandOverride = try container.decodeIfPresent(UsageBand.self, forKey: .bandOverride)
        self.prefersUsedText = try container.decodeIfPresent(Bool.self, forKey: .prefersUsedText) ?? false
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encodeIfPresent(group, forKey: .group)
        try container.encode(label, forKey: .label)
        try container.encodeIfPresent(usedFraction, forKey: .usedFraction)
        try container.encodeIfPresent(remaining, forKey: .remaining)
        try container.encodeIfPresent(used, forKey: .used)
        try container.encodeIfPresent(detail, forKey: .detail)
        try container.encodeIfPresent(money, forKey: .money)
        try container.encodeIfPresent(usedText, forKey: .usedText)
        try container.encodeIfPresent(resetsAt, forKey: .resetsAt)
        try container.encodeIfPresent(duration, forKey: .duration)
        try container.encodeIfPresent(bandOverride, forKey: .bandOverride)
        if prefersUsedText {
            try container.encode(prefersUsedText, forKey: .prefersUsedText)
        }
    }
}

public struct UsageBlock: Equatable, Sendable {
    public let reason: String
    public let resetsAt: Date?

    public init(reason: String, resetsAt: Date?) {
        self.reason = reason
        self.resetsAt = resetsAt
    }
}

public struct CodexTokenUsage: Codable, Equatable, Sendable {
    public struct Summary: Codable, Equatable, Sendable {
        public let lifetimeTokens: Int?
        public let peakDailyTokens: Int?
        public let longestRunningTurnSeconds: Double?
        public let currentStreakDays: Int?
        public let longestStreakDays: Int?
    }

    public struct DailyBucket: Codable, Equatable, Identifiable, Sendable {
        public let startDate: String
        public let tokens: Int

        public var id: String { startDate }
    }

    public let summary: Summary?
    public let dailyUsageBuckets: [DailyBucket]
}

public enum UsageSourceKind: Equatable, Sendable {
    case usage
    case system
}

public enum UsageFreshness: Equatable, Sendable {
    case standard
    case live
    case fromSource
}

/// The reading of one source or account as an app shows it.
public struct UsageSnapshot: Identifiable, Equatable, Sendable {
    public let id: String
    public var displayName: String
    /// The host's name for the source's mark.
    public let glyphName: String
    public let fidelity: UsageFidelity
    public var status: UsageStatus
    public var windows: [UsageLimitWindow]
    public var headlineID: String?
    public var weeklyID: String?
    public var block: UsageBlock?
    public var kind: UsageSourceKind
    public var sourceProviderID: String?
    public var tokenUsage: CodexTokenUsage?
    public var plan: String?
    public var accountName: String?
    public var resetCredits: UsageResetCredits?
    public var headerAccessory: String?
    public var readAt: Date?
    public var readSource: String?
    public var lastError: String?
    public var notice: String?
    public var accountBadge: String?
    public var accountLive: Bool
    public var accountID: String?

    public var providerID: String { sourceProviderID ?? id }

    public init(
        id: String, displayName: String, glyphName: String,
        fidelity: UsageFidelity, status: UsageStatus, windows: [UsageLimitWindow],
        headlineID: String? = nil, weeklyID: String? = nil, block: UsageBlock? = nil,
        kind: UsageSourceKind = .usage, sourceProviderID: String? = nil, tokenUsage: CodexTokenUsage? = nil,
        plan: String? = nil, accountName: String? = nil, resetCredits: UsageResetCredits? = nil,
        headerAccessory: String? = nil, readAt: Date? = nil, readSource: String? = nil,
        lastError: String? = nil, notice: String? = nil, accountBadge: String? = nil,
        accountLive: Bool = false, accountID: String? = nil
    ) {
        self.id = id
        self.displayName = displayName
        self.glyphName = glyphName
        self.fidelity = fidelity
        self.status = status
        self.windows = windows
        self.headlineID = headlineID
        self.weeklyID = weeklyID
        self.block = block
        self.kind = kind
        self.sourceProviderID = sourceProviderID
        self.tokenUsage = tokenUsage
        self.plan = plan
        self.accountName = accountName
        self.resetCredits = resetCredits
        self.headerAccessory = headerAccessory
        self.readAt = readAt
        self.readSource = readSource
        self.lastError = lastError
        self.notice = notice
        self.accountBadge = accountBadge
        self.accountLive = accountLive
        self.accountID = accountID
    }
}
