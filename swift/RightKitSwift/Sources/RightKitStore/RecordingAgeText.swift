import Foundation

/// Length and age of a recording waiting to be handled, in the host's words.
public struct RecordingAgeText: Sendable {
    public var minutes: @Sendable (Int) -> String
    public var hours: @Sendable (Int) -> String
    public var days: @Sendable (Int) -> String

    public init(
        minutes: @escaping @Sendable (Int) -> String,
        hours: @escaping @Sendable (Int) -> String,
        days: @escaping @Sendable (Int) -> String
    ) {
        self.minutes = minutes
        self.hours = hours
        self.days = days
    }

    public func age(_ date: Date, now: Date = Date()) -> String {
        let seconds = max(0, now.timeIntervalSince(date))
        if seconds < 3600 { return minutes(Int(seconds / 60)) }
        if seconds < 86_400 { return hours(Int(seconds / 3600)) }
        return days(Int(seconds / 86_400))
    }

    /// Whole seconds as `m:ss`, minutes unpadded.
    public static func duration(_ seconds: TimeInterval) -> String {
        let total = max(0, Int(seconds.rounded(.down)))
        return String(format: "%d:%02d", total / 60, total % 60)
    }
}
