import Foundation

/// The words a host supplies for a recent time.
public struct AppsAgoWording: Sendable {
    public let justNow: String
    /// Takes the whole minutes.
    public let minutes: @Sendable (Int) -> String
    /// Takes the whole hours.
    public let hours: @Sendable (Int) -> String

    public init(
        justNow: String,
        minutes: @escaping @Sendable (Int) -> String,
        hours: @escaping @Sendable (Int) -> String
    ) {
        self.justNow = justNow
        self.minutes = minutes
        self.hours = hours
    }
}

/// How times and paths are shown. Times are Unix seconds.
public enum AppsTextFormat {
    /// The path with a user's home folder written as `~`.
    public static func shortPath(_ path: String) -> String {
        path.replacingOccurrences(of: "^/Users/[^/]+", with: "~", options: .regularExpression)
    }

    /// Minutes or hours ago within a day, the month and day after that.
    public static func ago(_ seconds: Int64, now: Date = Date(), wording: AppsAgoWording) -> String {
        let elapsed = max(0, now.timeIntervalSince1970 - Double(seconds))
        if elapsed < 90 { return wording.justNow }
        if elapsed < 3600 { return wording.minutes(Int((elapsed / 60).rounded())) }
        if elapsed < 86400 { return wording.hours(Int((elapsed / 3600).rounded())) }
        return monthDay(seconds)
    }

    public static func monthDay(_ seconds: Int64) -> String {
        let formatter = DateFormatter()
        formatter.setLocalizedDateFormatFromTemplate("MMMd")
        return formatter.string(from: Date(timeIntervalSince1970: Double(seconds)))
    }

    public static func dateTime(_ seconds: Int64) -> String {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter.string(from: Date(timeIntervalSince1970: Double(seconds)))
    }
}
