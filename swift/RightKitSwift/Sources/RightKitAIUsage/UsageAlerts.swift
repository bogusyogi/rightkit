#if os(macOS)
import Foundation
import RightKitSystem

public enum UsageAlertKind: Equatable, Sendable {
    case reset
    case sessionLimitReached
    case weeklyLimitReached

    /// Which of the person's alert choices govern this alert.
    public var alertKind: RightKitAlertKind {
        switch self {
        case .reset: .usageResetNotice
        case .sessionLimitReached: .sessionLimit
        case .weeklyLimitReached: .weeklyLimit
        }
    }
}

/// A limit window that reset or ran out.
public struct UsageAlert: Equatable, Sendable {
    public let kind: UsageAlertKind
    public let snapshot: UsageSnapshot
    public let window: UsageLimitWindow
    public let previousFraction: Double
    public let currentFraction: Double

    /// What a limit that ran out is called.
    public enum LimitName: Equatable, Sendable {
        case fiveHour, session, weekly
        case labelled(String)
    }

    public var limitName: LimitName {
        if kind == .sessionLimitReached { return window.duration == 5 * 3600 ? .fiveHour : .session }
        return RightKitUsageGaugeNames.role(ofWindow: window.id) == "weekly" ? .weekly : .labelled(window.label)
    }
}

/// Reports once per window that a headline limit reset: its reset date rolled over, or its use dropped far.
@MainActor
public final class UsageResetWatcher {
    private struct TrackedState {
        var fraction: Double
        var resetsAt: Date?
        var peakFraction: Double
        var lastAlertedResetDate: Date?
    }

    private var states: [String: TrackedState] = [:]
    private let isMuted: (String) -> Bool
    private let report: (UsageAlert) -> Void
    private let now: () -> Date

    public init(
        isMuted: @escaping (String) -> Bool = { _ in false },
        report: @escaping (UsageAlert) -> Void,
        now: @escaping () -> Date = Date.init
    ) {
        self.isMuted = isMuted
        self.report = report
        self.now = now
    }

    public func observe(_ snapshots: [UsageSnapshot]) {
        for snapshot in snapshots {
            observe(snapshot)
        }
    }

    private func observe(_ snapshot: UsageSnapshot) {
        guard !snapshot.status.isStale else {
            states.removeValue(forKey: snapshot.id)
            return
        }
        guard let headline = snapshot.headline,
              let fraction = snapshot.usedFraction else { return }

        guard var previous = states[snapshot.id] else {
            states[snapshot.id] = TrackedState(
                fraction: fraction,
                resetsAt: headline.resetsAt,
                peakFraction: fraction,
                lastAlertedResetDate: headline.resetsAt
            )
            return
        }

        let previousWindowElapsed = previous.resetsAt.map { $0 <= now() } ?? false
        let isDateRolled = previousWindowElapsed
            && headline.resetsAt != nil
            && previous.resetsAt != nil
            && headline.resetsAt! > previous.resetsAt!
            && (previous.lastAlertedResetDate == nil || headline.resetsAt! > previous.lastAlertedResetDate!)

        let droppedSignificantly = fraction < previous.fraction
            && (previous.fraction - fraction >= 0.20 || (previous.peakFraction >= 0.30 && fraction <= 0.10))

        let hadSignificantUsage = previous.peakFraction >= 0.15

        let canInferResetFromDrop = droppedSignificantly
            && (previous.resetsAt == nil || previousWindowElapsed)

        if (isDateRolled || canInferResetFromDrop) && hadSignificantUsage && !isMuted(snapshot.id) {
            report(UsageAlert(kind: .reset, snapshot: snapshot, window: headline,
                              previousFraction: previous.fraction, currentFraction: fraction))

            previous.fraction = fraction
            previous.peakFraction = fraction
            previous.resetsAt = headline.resetsAt
            previous.lastAlertedResetDate = headline.resetsAt
            states[snapshot.id] = previous
        } else {
            previous.fraction = fraction
            previous.peakFraction = max(previous.peakFraction, fraction)
            previous.resetsAt = headline.resetsAt
            states[snapshot.id] = previous
        }
    }
}

/// Reports a session or weekly limit once when it runs out. The headline window is the session; another ungrouped
/// window counts when it is a week long.
@MainActor
public final class UsageLimitWatcher {
    private var tracker: RightKitLimitTracker
    private let isMuted: (String) -> Bool
    private let report: (UsageAlert) -> Void

    public init(
        isMuted: @escaping (String) -> Bool = { _ in false },
        report: @escaping (UsageAlert) -> Void,
        now: @escaping () -> Date = Date.init,
        ledger: RightKitLimitLedger = RightKitLimitLedger()
    ) {
        self.isMuted = isMuted
        self.report = report
        self.tracker = RightKitLimitTracker(ledger: ledger, now: now)
    }

    private func isWeekly(_ window: UsageLimitWindow) -> Bool {
        window.duration.map { UsageWeeklyHeadline.week.contains($0) } ?? false
    }

    public func observe(_ snapshots: [UsageSnapshot]) {
        for snapshot in snapshots {
            observe(snapshot)
        }
    }

    private func observe(_ snapshot: UsageSnapshot) {
        guard !snapshot.status.isStale else {
            tracker.forget(snapshot.id)
            return
        }
        let headlineID = snapshot.headline?.id
        var watched: [String: UsageLimitWindow] = [:]
        var readings: [RightKitLimitReading] = []

        for window in snapshot.windows where window.group == nil {
            guard let fraction = window.usedFraction else { continue }
            let isSession = window.id == headlineID
            guard isSession || isWeekly(window) else { continue }
            watched[window.id] = window
            readings.append(RightKitLimitReading(
                windowID: window.id, usedFraction: fraction, resetsAt: window.resetsAt,
                isExhausted: fraction >= 1.0 || (isSession && snapshot.block != nil)))
        }

        for reached in tracker.observe(snapshot.id, windows: readings, muted: isMuted(snapshot.id)) {
            guard let window = watched[reached.windowID] else { continue }
            report(UsageAlert(
                kind: window.id == headlineID ? .sessionLimitReached : .weeklyLimitReached,
                snapshot: snapshot, window: window,
                previousFraction: reached.previousFraction, currentFraction: reached.currentFraction))
        }
    }
}

/// A headline limit that passed a percentage.
public struct UsageThresholdAlert: Equatable, Sendable {
    public let threshold: Int
    public let providerID: String
    public let providerName: String
    public let windowLabel: String
    /// The host's name for the source's mark.
    public let glyphName: String
    public let usedPercent: Int
    public let resetsAt: Date?

    /// A threshold of the whole limit is the limit reached, not a share of it used.
    public var isLimitReached: Bool { threshold >= 100 }
}

@MainActor
public final class UsageThresholdNotifier {
    private var tracker = RightKitThresholdTracker()
    private let isMuted: (String) -> Bool
    private let deliver: (UsageThresholdAlert) -> Void

    public init(isMuted: @escaping (String) -> Bool = { _ in false },
                deliver: @escaping (UsageThresholdAlert) -> Void) {
        self.isMuted = isMuted
        self.deliver = deliver
    }

    public func observe(_ snapshots: [UsageSnapshot]) {
        for snapshot in snapshots {
            observe(snapshot)
        }
    }

    private func observe(_ snapshot: UsageSnapshot) {
        let percent = snapshot.usedFraction.map { $0 * 100 }
        let crossed = tracker.observe(id: snapshot.id, percent: percent,
                                      isStale: snapshot.status.isStale, muted: isMuted(snapshot.id))
        guard !crossed.isEmpty, let percent, let headline = snapshot.headline else { return }
        for threshold in crossed {
            deliver(UsageThresholdAlert(
                threshold: threshold,
                providerID: snapshot.id,
                providerName: snapshot.displayName,
                windowLabel: headline.label,
                glyphName: snapshot.glyphName,
                usedPercent: Int((percent).rounded()),
                resetsAt: headline.resetsAt
            ))
        }
    }
}
#endif
