import Foundation

/// A used fraction as percentage figures, without the percent sign.
public enum UsagePercent {
    public static func halves(for fraction: Double) -> (used: String, left: String) {
        let value = fraction * 100
        let fractional = (value > 0 && value < 1) || (value > 99 && value < 100)
        guard fractional else {
            let used = Int(value.rounded())
            return ("\(used)", "\(max(0, 100 - used))")
        }
        let left = max(0, 100 - value)
        return (small(value), left > 99.9 ? ">99.9" : small(left))
    }

    public static func text(for fraction: Double) -> String {
        let value = fraction * 100
        guard value > 0, value < 1 else { return "\(Int(value.rounded()))" }
        return small(value)
    }

    /// The whole percentage of a fraction held to 0...1.
    public static func rounded(_ fraction: Double) -> Int {
        Int((min(max(fraction, 0), 1) * 100).rounded())
    }

    private static func small(_ value: Double) -> String {
        if value <= 0 { return "0" }
        let tenths = (value * 10).rounded() / 10
        if tenths < 0.1 { return "<0.1" }
        if tenths > 99.9 { return ">99.9" }
        return String(format: "%.1f", locale: Locale(identifier: "en_US_POSIX"), tenths)
    }
}

extension UsageBand {
    /// The band of a reading; a blocked source is exhausted, and a row's own band comes before the limits.
    public static func band(for usedFraction: Double?, isBlocked: Bool = false, override: UsageBand? = nil,
                            watchLimit: Double, criticalLimit: Double) -> UsageBand {
        if isBlocked { return .exhausted }
        if let override { return override }
        switch usedFraction ?? 0 {
        case ..<watchLimit: return .ample
        case ..<criticalLimit: return .watch
        case ..<1.0: return .critical
        default:      return .exhausted
        }
    }
}

/// Where a used fraction stands on a colour ramp that turns at the watch limit.
public enum UsageRampPosition: Equatable, Sendable {
    /// No usable limit: one colour below a full window, the last one from there.
    case flat(full: Bool)
    case beforeWatch(Double)
    case afterWatch(Double)

    public init(usedFraction: Double, watchLimit: Double) {
        let f = min(max(usedFraction, 0), 1)
        guard watchLimit > 0, watchLimit < 1 else {
            self = .flat(full: f >= 1)
            return
        }
        self = f < watchLimit ? .beforeWatch(f / watchLimit) : .afterWatch((f - watchLimit) / (1 - watchLimit))
    }
}

/// How a reading is coloured: one step for its band, or a place on the ramp between bands.
public enum UsageTone: Equatable, Sendable {
    case band(UsageBand)
    case ramp(UsageRampPosition)
}

extension UsageBand {
    /// A blocked reading and a row that sets its own band step straight to it; only the others ramp.
    public static func tone(for usedFraction: Double?, isBlocked: Bool = false, override: UsageBand? = nil,
                            ramps: Bool, watchLimit: Double, criticalLimit: Double) -> UsageTone {
        guard !isBlocked, override == nil, ramps else {
            return .band(band(for: usedFraction, isBlocked: isBlocked, override: override,
                              watchLimit: watchLimit, criticalLimit: criticalLimit))
        }
        return .ramp(UsageRampPosition(usedFraction: usedFraction ?? 0, watchLimit: watchLimit))
    }
}

extension UsageBlock {
    /// The reset still ahead; one already past says nothing.
    public func upcomingReset(at now: Date) -> Date? {
        guard let resetsAt, resetsAt > now else { return nil }
        return resetsAt
    }
}

/// A count as a row shows it: exact below ten thousand, shortened above.
public enum UsageCount: Equatable, Sendable {
    case exact(Int)
    case short(String)

    public init(_ count: Int) {
        self = count < 10_000 ? .exact(count) : .short(UsageLimitWindow.compact(count))
    }
}

/// What a row says about its use. The host words it.
public enum UsageFigure: Equatable, Sendable {
    case share(used: String, left: String)
    case left(UsageCount)
    case used(UsageCount)
    case stated(String)
    case unknown
}

extension UsageLimitWindow {
    public static func compact(_ count: Int) -> String {
        if count < 10_000 { return "\(count)" }
        if count < 1_000_000 { return "\(count / 1_000)k" }
        return String(format: "%.1fM", Double(count) / 1_000_000)
    }

    public var figure: UsageFigure {
        if let usedFraction {
            let halves = UsagePercent.halves(for: usedFraction)
            return .share(used: halves.used, left: halves.left)
        }
        if let remaining { return .left(UsageCount(remaining)) }
        if let used {
            if let usedText { return .stated(usedText) }
            return .used(UsageCount(used))
        }
        return .unknown
    }
}

/// How old a reading is, or why there is no newer one. The host words it.
public enum UsageReadingAge: Equatable, Sendable {
    case failed(reason: String, since: Date?)
    case read(from: String, at: Date)
    case updated(at: Date)
}

/// Rows in a row that share one group.
public struct UsageWindowGroup: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String?
    public var windows: [UsageLimitWindow]
}

extension UsageSnapshot {
    public var hasAvailableResetCredits: Bool {
        availableResetCredits(at: Date()) != nil
    }

    public func availableResetCredits(at now: Date) -> UsageResetCredits? {
        guard let credits = resetCredits?.unexpired(at: now), credits.availableCount > 0 else { return nil }
        return credits
    }

    public var headline: UsageLimitWindow? {
        guard let headlineID else { return windows.first }
        return windows.first { $0.id == headlineID }
    }

    public var usedFraction: Double? { headline?.usedFraction }
    public var bandOverride: UsageBand? { headline?.bandOverride }

    private var weeklyLimitWindow: UsageLimitWindow? {
        guard let weeklyID else { return nil }
        return windows.first { $0.id == weeklyID }
    }

    public var weeklyWindow: UsageLimitWindow? {
        guard let weeklyLimitWindow else { return nil }
        guard weeklyID != headlineID else { return nil }
        return weeklyLimitWindow
    }

    public var weeklyFraction: Double? { weeklyWindow?.usedFraction }

    private func headlineText(empty: String) -> String {
        if headline?.prefersUsedText == true, let usedText = headline?.usedText { return usedText }
        if let usedFraction { return UsagePercent.text(for: usedFraction) + "%" }
        if let remaining = headline?.remaining { return UsageLimitWindow.compact(remaining) }
        if let usedText = headline?.usedText { return usedText }
        if let used = headline?.used { return UsageLimitWindow.compact(used) }
        return empty
    }

    public var hasReading: Bool { !windows.isEmpty }

    /// When a reading that is still shown stopped updating; nil while it is current or there is none.
    public var staleReadingSince: Date? {
        guard hasReading, let since = status.staleSince, since != .distantPast else { return nil }
        return since
    }

    /// The one note a card header has room for: the source's own, else the host's, else the reading's age
    /// unless a freshness line already says it.
    public func headerNote(activity: String?, freshness: String?, staleAge: String?) -> String? {
        headerAccessory ?? activity ?? (freshness == nil ? staleAge : nil)
    }

    public var windowGroupCount: Int { Set(windows.compactMap(\.group)).count }

    public var compactRowCount: Int {
        windows.filter { $0.usedFraction == nil && ($0.used != nil || $0.detail != nil) }.count
    }

    /// The weekly share beside the main one, when both are shares.
    public func pairedWeeklyFraction(shown: Bool) -> Double? {
        guard shown, hasReading, usedFraction != nil, headline?.prefersUsedText != true else { return nil }
        return weeklyFraction
    }

    /// The headline figure, with the weekly share after a slash when `withWeekly`. `empty` stands for no figure.
    public func readingText(withWeekly: Bool, empty: String) -> String {
        guard hasReading else { return empty }
        let main = headlineText(empty: empty)
        guard let weekly = pairedWeeklyFraction(shown: withWeekly) else { return main }
        return "\(main)/\(UsagePercent.text(for: weekly))%"
    }

    /// A read that is younger than 30 seconds and has no failure says nothing, unless it names its source.
    public func readingAge(now: Date) -> UsageReadingAge? {
        if let lastError { return .failed(reason: lastError, since: readAt) }
        guard let readAt, hasReading else { return nil }
        if let readSource { return .read(from: readSource, at: readAt) }
        guard now.timeIntervalSince(readAt) > 30 else { return nil }
        return .updated(at: readAt)
    }

    public var windowGroups: [UsageWindowGroup] {
        var result: [UsageWindowGroup] = []
        for window in windows {
            if let last = result.last, last.title == window.group {
                result[result.count - 1].windows.append(window)
            } else {
                result.append(UsageWindowGroup(id: window.group ?? window.id, title: window.group, windows: [window]))
            }
        }
        return result
    }
}

extension UsageResetCredits {
    /// The next expiry still ahead, while there is a credit to lose.
    public func upcomingExpiry(at now: Date) -> Date? {
        guard availableCount > 0, let date = nextExpiry, date > now else { return nil }
        return date
    }
}
