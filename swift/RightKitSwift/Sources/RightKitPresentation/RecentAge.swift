import Foundation

/// How long ago something happened, in the steps a list row shows. The host words each step.
public enum RightKitRecentAge: Equatable, Sendable {
    case justNow
    case minutes(Int)
    case hours(Int)
    case yesterday
    /// A date older than a day, with the `DateFormatter` template that suits it.
    case date(template: String)

    public init(from then: Date, now: Date, calendar: Calendar = .current) {
        let age = max(0, now.timeIntervalSince(then))
        if age < 60 {
            self = .justNow
        } else if age < 3600 {
            self = .minutes(Int(age / 60))
        } else if age < 86_400 {
            self = .hours(Int(age / 3600))
        } else if let yesterday = calendar.date(byAdding: .day, value: -1, to: now),
                  calendar.isDate(then, inSameDayAs: yesterday) {
            self = .yesterday
        } else if age < 7 * 86_400 {
            self = .date(template: "EEE")
        } else if calendar.component(.year, from: then) == calendar.component(.year, from: now) {
            self = .date(template: "d MMM")
        } else {
            self = .date(template: "d MMM y")
        }
    }
}

/// How long ago a millisecond time was, as one whole number and a unit: `42s`, `3m`, `5h`, `2d`.
public enum RightKitCompactAge {
    public static func text(
        ms: Double, now: Date = Date(), seconds: String = "s", minutes: String = "m", hours: String = "h", days: String = "d"
    ) -> String {
        let secs = max(0, Int((now.timeIntervalSince1970 * 1000 - ms) / 1000))
        if secs < 60 { return "\(secs)\(seconds)" }
        if secs < 3600 { return "\(secs / 60)\(minutes)" }
        if secs < 86400 { return "\(secs / 3600)\(hours)" }
        return "\(secs / 86400)\(days)"
    }
}

/// An age rounded to minutes, then to hours with the minutes left over. The host words each step.
public enum RightKitElapsed: Equatable, Sendable {
    case justNow
    case minutes(Int)
    case hours(Int, minutes: Int)

    public init(from then: Date, now: Date) {
        let seconds = max(0, now.timeIntervalSince(then))
        let minutes = Int((seconds / 60).rounded())
        if seconds < 45 {
            self = .justNow
        } else if minutes < 60 {
            self = .minutes(max(1, minutes))
        } else {
            self = .hours(minutes / 60, minutes: minutes % 60)
        }
    }
}

public enum RightKitURLDisplay {
    /// The path and query of a web address, empty for the root or for text that has no host.
    public static func pathAndQuery(of url: String) -> String {
        guard let parsed = URL(string: url), parsed.host != nil else { return "" }
        var path = parsed.path
        if path == "/" { path = "" }
        if let query = parsed.query { path += "?" + query }
        return path
    }
}
