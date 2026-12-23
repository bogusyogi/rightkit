import Foundation

/// One session or weekly limit window as it reads now.
public struct RightKitLimitReading: Equatable, Sendable {
    public var windowID: String
    public var usedFraction: Double
    public var resetsAt: Date?
    public var isExhausted: Bool

    public init(windowID: String, usedFraction: Double, resetsAt: Date?, isExhausted: Bool) {
        self.windowID = windowID
        self.usedFraction = usedFraction
        self.resetsAt = resetsAt
        self.isExhausted = isExhausted
    }
}

/// A window that has just run out.
public struct RightKitLimitReached: Equatable, Sendable {
    public let windowID: String
    public let previousFraction: Double
    public let currentFraction: Double
    public let resetsAt: Date?
}

/// Which limits were already announced, kept across launches when given a defaults store.
public final class RightKitLimitLedger {
    private static let sameResetSeconds: TimeInterval = 120

    private let defaults: UserDefaults?
    private let defaultsKey: String
    private var raised: [String: TimeInterval]

    public init(defaults: UserDefaults? = nil, key: String = "usageLimitRaised") {
        self.defaults = defaults
        self.defaultsKey = key
        raised = (defaults?.dictionary(forKey: key) as? [String: TimeInterval]) ?? [:]
    }

    public func isRaised(_ key: String, resetsAt: Date?) -> Bool {
        guard let resetsAt, let stored = raised[key] else { return false }
        return abs(stored - resetsAt.timeIntervalSince1970) <= Self.sameResetSeconds
    }

    public func record(_ key: String, resetsAt: Date?) {
        guard let resetsAt else { return }
        raised[key] = resetsAt.timeIntervalSince1970
        defaults?.set(raised, forKey: defaultsKey)
    }
}

/// Reports each limit window once when it runs out. The first reading of a window only records where
/// it stands.
public struct RightKitLimitTracker {
    private struct Tracked {
        var seeded = false
        var isExhausted = false
        var resetsAt: Date?
        var fraction: Double = 0
    }

    private var states: [String: [String: Tracked]] = [:]
    private let ledger: RightKitLimitLedger
    private let now: () -> Date

    public init(ledger: RightKitLimitLedger = RightKitLimitLedger(), now: @escaping () -> Date = Date.init) {
        self.ledger = ledger
        self.now = now
    }

    /// Drops what is known about a source whose reading is stale.
    public mutating func forget(_ source: String) {
        states.removeValue(forKey: source)
    }

    /// While `muted`, a window that runs out is not marked, so it is reported once unmuted.
    public mutating func observe(_ source: String, windows readings: [RightKitLimitReading],
                                 muted: Bool) -> [RightKitLimitReached] {
        var windows = states[source] ?? [:]
        var reached: [RightKitLimitReached] = []

        for reading in readings {
            var tracked = windows[reading.windowID] ?? Tracked()

            if rolledOver(from: tracked.resetsAt, to: reading.resetsAt)
                || (reading.resetsAt == nil && reading.usedFraction < 0.95) {
                tracked.isExhausted = false
            }

            if !tracked.seeded {
                tracked.seeded = true
                tracked.isExhausted = reading.isExhausted
            } else if reading.isExhausted && !tracked.isExhausted && !muted {
                tracked.isExhausted = true
                let key = "\(source)|\(reading.windowID)"
                if !ledger.isRaised(key, resetsAt: reading.resetsAt) {
                    ledger.record(key, resetsAt: reading.resetsAt)
                    reached.append(RightKitLimitReached(
                        windowID: reading.windowID, previousFraction: tracked.fraction,
                        currentFraction: reading.usedFraction, resetsAt: reading.resetsAt))
                }
            }

            tracked.fraction = reading.usedFraction
            tracked.resetsAt = reading.resetsAt
            windows[reading.windowID] = tracked
        }

        states[source] = windows
        return reached
    }

    private func rolledOver(from previous: Date?, to current: Date?) -> Bool {
        guard let previous, let current else { return false }
        return previous <= now() && current > previous
    }
}
