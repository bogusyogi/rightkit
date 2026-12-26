import Foundation

/// Names for usage gauges, for hosts that publish what they show.
public enum RightKitUsageGaugeNames {
    /// The name in `fixed`, else `account0`, `account1`... for an extra account and `profile0`... for any other.
    public static func numbered(_ gauges: [(id: String, isAccount: Bool)], fixed: [String: String]) -> [String] {
        var profiles = 0
        var accounts = 0
        return gauges.map { gauge in
            if let name = fixed[gauge.id] { return name }
            if gauge.isAccount {
                defer { accounts += 1 }
                return "account\(accounts)"
            }
            defer { profiles += 1 }
            return "profile\(profiles)"
        }
    }

    /// The provider `id` belongs to: itself, or the one it is a `-` suffixed profile of.
    public static func family(of id: String, in providers: [String]) -> String? {
        providers.first { id == $0 || id.hasPrefix($0 + "-") }
    }

    public static func role(ofWindow id: String) -> String? {
        switch id {
        case "session", "primary": return "five_hour"
        case "weekly_all", "secondary": return "weekly"
        case "daily_pace": return "daily_pace"
        default: return nil
        }
    }
}

/// A gauge that needs attention.
public struct RightKitUsageWarning: Equatable, Sendable {
    public let name: String
    public let percent: Int

    /// Nil while the gauge is fine or has no current reading. A blocked account counts as full.
    public init?(name: String, isBlocked: Bool, hasCurrentReading: Bool, usedFraction: Double,
                 isCritical: (Double) -> Bool) {
        self.name = name
        if isBlocked {
            percent = 100
            return
        }
        guard hasCurrentReading, isCritical(usedFraction) else { return nil }
        percent = Int((usedFraction * 100).rounded())
    }

    /// The rule of a usage gauge: it warns when its reading is critical or exhausted, by the row's own
    /// band when it states one, else by the limits.
    public init?(name: String, isBlocked: Bool, hasCurrentReading: Bool, usedFraction: Double,
                 bandOverride: UsageBand?, watchLimit: Double, criticalLimit: Double) {
        self.init(name: name, isBlocked: isBlocked, hasCurrentReading: hasCurrentReading,
                  usedFraction: usedFraction) { fraction in
            let band = bandOverride
                ?? UsageBand.band(for: fraction, watchLimit: watchLimit, criticalLimit: criticalLimit)
            return band == .critical || band == .exhausted
        }
    }
}

extension RightKitUsageWarning {
    /// The warnings of `snapshots`, without those `excluding` names. A stale reading is not current, and a
    /// reading without a share counts as none used.
    public static func list(from snapshots: [UsageSnapshot], excluding: (UsageSnapshot) -> Bool,
                            watchLimit: Double, criticalLimit: Double) -> [RightKitUsageWarning] {
        snapshots.filter { !excluding($0) }.compactMap { snapshot in
            RightKitUsageWarning(
                name: snapshot.displayName, isBlocked: snapshot.block != nil,
                hasCurrentReading: snapshot.hasReading && !snapshot.status.isStale,
                usedFraction: snapshot.usedFraction ?? 0, bandOverride: snapshot.bandOverride,
                watchLimit: watchLimit, criticalLimit: criticalLimit)
        }
    }
}

extension Sequence where Element == RightKitUsageWarning {
    /// The fullest one, for a line that has room to name only one.
    public var worst: RightKitUsageWarning? { self.max { $0.percent < $1.percent } }
}
