#if !os(watchOS)
import Foundation
import RightKitAgentClient

public struct UsageCost: Equatable, Sendable {
    public private(set) var known: Double?
    public private(set) var hasUnknown = false

    public init(_ costs: [Double?] = []) {
        costs.forEach { add($0) }
    }

    public mutating func add(_ cost: Double?) {
        if let cost {
            known = (known ?? 0) + cost
        } else {
            hasUnknown = true
        }
    }

    public func label(unreported: String) -> String {
        guard let known else { return hasUnknown ? unreported : "$0.0000" }
        return UsageCost.amount(known) + (hasUnknown ? "+" : "")
    }

    public static func amount(_ value: Double) -> String {
        String(format: "$%.4f", value)
    }
}

public struct UsageProviderTotal {
    public let provider: String
    public let cost: UsageCost
    public let totalTokens: Int
}

public struct UsageSnapshot: Identifiable, Equatable, Sendable {
    public let id: String
    public let sessionId: String
    public let sessionTitle: String
    public let providerLabel: String?
    public let usage: UsageState
    public let recordedAt: Date

    public init(
        sessionId: String,
        sessionTitle: String,
        providerLabel: String?,
        usage: UsageState,
        recordedAt: Date = Date()
    ) {
        self.id = "\(sessionId)-\(recordedAt.timeIntervalSinceReferenceDate)"
        self.sessionId = sessionId
        self.sessionTitle = sessionTitle
        self.providerLabel = providerLabel
        self.usage = usage
        self.recordedAt = recordedAt
    }

    public var totalTokens: Int {
        usage.promptTokens + usage.completionTokens + usage.cacheReadTokens + usage.cacheCreationTokens
    }
}

extension UsageSnapshot {
    /// Provider, tokens and, only when some were read from cache, cached tokens.
    public func detailLine(
        separator: String, tokens: (_ count: Int) -> String, cached: (_ count: Int) -> String
    ) -> String {
        var parts = [providerLabel, tokens(totalTokens)].compactMap { $0 }
        if usage.cacheReadTokens > 0 { parts.append(cached(usage.cacheReadTokens)) }
        return parts.joined(separator: separator)
    }
}

public struct UsageLedger {
    public let snapshots: [UsageSnapshot]

    public init(sessions: [AgentSessionRecord<TranscriptMessage, UsageState>], live: UsageSnapshot? = nil) {
        var next = sessions.compactMap { record -> UsageSnapshot? in
            guard let usage = record.usage else { return nil }
            return UsageSnapshot(
                sessionId: record.id, sessionTitle: record.title, providerLabel: usage.providerLabel,
                usage: usage.totals, recordedAt: record.updatedAt
            )
        }
        if let live, live.usage != .empty { next.append(live) }
        snapshots = next
    }

    public var perSession: [UsageSnapshot] {
        var latestBySession: [String: UsageSnapshot] = [:]
        for snapshot in snapshots {
            latestBySession[snapshot.sessionId] = snapshot
        }
        return latestBySession.values.sorted { $0.recordedAt > $1.recordedAt }
    }

    public var perProvider: [UsageProviderTotal] {
        var totals: [String: (cost: UsageCost, tokens: Int)] = [:]
        for snapshot in perSession {
            guard let provider = snapshot.providerLabel else { continue }
            var entry = totals[provider] ?? (cost: UsageCost(), tokens: 0)
            entry.cost.add(snapshot.usage.costUsd)
            entry.tokens += snapshot.totalTokens
            totals[provider] = entry
        }
        return totals
            .map { UsageProviderTotal(provider: $0.key, cost: $0.value.cost, totalTokens: $0.value.tokens) }
            .sorted { ($0.cost.known ?? -1, $0.totalTokens) > ($1.cost.known ?? -1, $1.totalTokens) }
    }

    /// The providers with a reported cost, the ones a spend chart can draw.
    public var pricedProviders: [(provider: String, cost: Double)] {
        perProvider.compactMap { total in total.cost.known.map { (provider: total.provider, cost: $0) } }
    }

    public var grandTotalCost: UsageCost {
        UsageCost(perSession.map(\.usage.costUsd))
    }

    public var grandTotalCacheReadTokens: Int {
        perSession.reduce(0) { $0 + $1.usage.cacheReadTokens }
    }

    public var grandTotalCacheCreationTokens: Int {
        perSession.reduce(0) { $0 + $1.usage.cacheCreationTokens }
    }

    public var grandTotalTokens: Int {
        perSession.reduce(0) { $0 + $1.totalTokens }
    }
}
#endif
