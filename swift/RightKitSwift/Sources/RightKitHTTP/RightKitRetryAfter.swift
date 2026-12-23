import Foundation

/// Reading a `429` answer: how long the server asked for and how long to stand off.
public enum RightKitRetryAfter {
    /// `Retry-After` as seconds: delta-seconds or an HTTP date.
    public static func seconds(_ header: String?, now: Date = Date()) -> TimeInterval? {
        guard let header = header?.trimmingCharacters(in: .whitespacesAndNewlines), !header.isEmpty else { return nil }
        if let seconds = TimeInterval(header), seconds.isFinite { return max(0, seconds) }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(identifier: "GMT")
        formatter.dateFormat = "EEE, dd MMM yyyy HH:mm:ss zzz"
        guard let date = formatter.date(from: header) else { return nil }
        return max(0, date.timeIntervalSince(now))
    }

    /// Doubles from `floor` per attempt, never below what the server asked, never above `ceiling`.
    public static func backoff(
        attempt: Int, retryAfter: TimeInterval?, floor: TimeInterval = 60, ceiling: TimeInterval = 15 * 60
    ) -> TimeInterval {
        let doubled = floor * pow(2, Double(min(max(attempt, 0), 4)))
        return min(ceiling, max(doubled, retryAfter ?? 0))
    }
}
