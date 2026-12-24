import Foundation

/// Use compared with an even pace over the window.
public struct UsagePace: Equatable, Sendable {
    public let percentagePoints: Double

    public init(percentagePoints: Double) { self.percentagePoints = percentagePoints }

    public var isDeficit: Bool { percentagePoints > 0 }

    /// The distance from an even pace in percentage points, without a sign.
    public var figure: String {
        let magnitude = abs(percentagePoints)
        let rounded = (magnitude * 10).rounded() / 10
        return rounded == 0 && magnitude > 0
            ? "<0.1"
            : String(format: "%.1f", locale: Locale(identifier: "en_US_POSIX"), rounded)
                .replacingOccurrences(of: ".0", with: "")
    }
}

extension UsageLimitWindow {
    public func usagePace(now: Date) -> UsagePace? {
        guard let usedFraction, usedFraction.isFinite, usedFraction >= 0,
              let duration, duration.isFinite, duration > 0,
              let resetsAt else { return nil }
        let remainingTime = resetsAt.timeIntervalSince(now)
        guard remainingTime.isFinite, remainingTime > 0 else { return nil }
        let remainingFraction = min(remainingTime / duration, 1)
        let elapsedFraction = 1 - remainingFraction
        let spentFraction = min(usedFraction, 1)
        return UsagePace(
            percentagePoints: (spentFraction - elapsedFraction) * 100
        )
    }
}

/// Seven day allowances of a weekly limit, with today's at the head of the reading.
public enum UsageDailyPace {
    public static let windowID = "daily_pace"
    private static let dayLength: TimeInterval = 86_400
    private static let days = 7
    private static let weekLength: TimeInterval = Double(days) * dayLength

    struct Reading: Equatable {
        let usedFraction: Double
        let allowedFraction: Double
        let dayIndex: Int
        let dayEndsAt: Date
    }

    static func reading(weekly: UsageLimitWindow, now: Date) -> Reading? {
        guard let used = weekly.usedFraction, used.isFinite, used >= 0,
              let resetsAt = weekly.resetsAt else { return nil }
        let start = resetsAt.addingTimeInterval(-weekLength)
        let elapsed = min(max(now.timeIntervalSince(start), 0), weekLength)
        let dayIndex = min(days - 1, Int(elapsed / dayLength))
        let allowed = Double(dayIndex + 1) / Double(days)
        let dayEnds = dayIndex == days - 1
            ? resetsAt
            : start.addingTimeInterval(Double(dayIndex + 1) * dayLength)
        return Reading(usedFraction: used / allowed, allowedFraction: allowed,
                       dayIndex: dayIndex, dayEndsAt: dayEnds)
    }

    static func window(weekly: UsageLimitWindow, label: String, now: Date) -> UsageLimitWindow? {
        guard let reading = reading(weekly: weekly, now: now) else { return nil }
        return UsageLimitWindow(id: windowID, label: label,
                                usedFraction: reading.usedFraction, resetsAt: reading.dayEndsAt)
    }

    static func apply(to snapshot: UsageSnapshot, label: String, now: Date) -> UsageSnapshot {
        guard !snapshot.windows.contains(where: { $0.id == windowID }),
              let weekly = snapshot.windows.first(where: { $0.id == "weekly_all" }),
              let daily = window(weekly: weekly, label: label, now: now) else { return snapshot }
        var paced = snapshot
        paced.windows.insert(daily, at: 0)
        paced.headlineID = windowID
        paced.weeklyID = snapshot.windows.contains { $0.id == "session" } ? "session" : nil
        return paced
    }

    /// Paces the snapshots that `applies` picks. `label` names today's row.
    public static func apply(to snapshots: [UsageSnapshot], enabled: Bool, label: String, now: Date = Date(),
                             where applies: (UsageSnapshot) -> Bool) -> [UsageSnapshot] {
        guard enabled else { return snapshots }
        return snapshots.map { applies($0) ? apply(to: $0, label: label, now: now) : $0 }
    }
}

/// Swaps the headline and weekly readings so the week leads.
public enum UsageWeeklyHeadline {
    /// How long a window may be to count as weekly.
    static let week: ClosedRange<TimeInterval> = (6 * 86_400)...(8 * 86_400)

    static func apply(to snapshot: UsageSnapshot) -> UsageSnapshot {
        guard let weeklyID = snapshot.weeklyID,
              weeklyID != snapshot.headlineID,
              let weekly = snapshot.windows.first(where: { $0.id == weeklyID }),
              let weeklyLength = weekly.duration, week.contains(weeklyLength)
        else { return snapshot }

        let headline = snapshot.windows.first { $0.id == snapshot.headlineID }
        if let headlineLength = headline?.duration, headlineLength >= weeklyLength {
            return snapshot
        }

        var led = snapshot
        led.headlineID = weeklyID
        led.weeklyID = headline?.id
        return led
    }

    public static func apply(to snapshots: [UsageSnapshot], enabled: Bool) -> [UsageSnapshot] {
        guard enabled else { return snapshots }
        return snapshots.map(apply(to:))
    }
}
