import Foundation

/// When a resident engine whose runs are used up is started again: a bounded number of quick
/// retries with doubled pauses, then one a day (and one at once when the program changes,
/// which the supervisor watches for). The Rust `resident_supervisor` has the same rule.
public enum RightKitExhaustedRetry {
    public static let quickRetries = 3
    public static let daily: TimeInterval = 24 * 3600
    /// The exit code of an engine supervisor that gave up by itself.
    public static let gaveUpExit: Int32 = 72

    /// The pause before the next start when `retries` quick retries have been made.
    public static func delay(afterRetries retries: Int, base: TimeInterval) -> TimeInterval {
        guard retries < quickRetries else { return daily }
        return base * TimeInterval(1 << max(retries, 0))
    }

    /// The words for how long until `next`, as the Rust status says them.
    public static func wait(until next: Date, now: Date = Date()) -> String {
        let seconds = Int(max(next.timeIntervalSince(now), 0))
        if seconds >= 3600 { return "\((seconds + 3599) / 3600) h" }
        if seconds >= 60 { return "\((seconds + 59) / 60) min" }
        return "\(seconds) s"
    }
}
