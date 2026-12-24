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
