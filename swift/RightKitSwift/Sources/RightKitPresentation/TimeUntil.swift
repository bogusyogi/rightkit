import Foundation

/// How long until something happens, in the steps a card shows. The host words each step.
public enum RightKitTimeUntil: Equatable, Sendable {
    case past
    case seconds(Int)
    case minutes(Int)
    case hours(Int, minutes: Int)
    case days(Int, hours: Int)
    /// An hour or more away, with the `DateFormatter` template that suits it.
    case date(template: String)

    /// `remaining` counts down in days, hours and minutes; without it a time an hour or more away is a date.
    public init(_ date: Date, now: Date, calendar: Calendar = .current, remaining: Bool = false) {
        let seconds = date.timeIntervalSince(now)
        let wholeSeconds = Int(seconds.rounded())
        let minutes = max(1, Int((seconds / 60).rounded()))
        if seconds <= 0 {
            self = .past
        } else if wholeSeconds < 60 {
            self = .seconds(max(1, wholeSeconds))
        } else if minutes < 60 {
            self = .minutes(minutes)
        } else if !remaining {
            self = .date(template: Self.dateTemplate(for: date, now: now, calendar: calendar))
        } else if minutes / 60 >= 24 {
            self = .days(minutes / 60 / 24, hours: minutes / 60 % 24)
        } else {
            self = .hours(minutes / 60, minutes: minutes % 60)
        }
    }

    /// The weekday and time within a week, the date after it.
    public static func dateTemplate(for date: Date, now: Date, calendar: Calendar = .current) -> String {
        daysApart(from: now, to: date, calendar: calendar) >= 7 ? "MMM d" : "E j:mm"
    }

    /// The time alone on the same day, with the weekday from the next one.
    public static func clockTemplate(for date: Date, now: Date, calendar: Calendar = .current) -> String {
        daysApart(from: now, to: date, calendar: calendar) >= 1 ? "E j:mm" : "j:mm"
    }

    public static func daysApart(from: Date, to: Date, calendar: Calendar = .current) -> Int {
        let start = calendar.startOfDay(for: from)
        let end = calendar.startOfDay(for: to)
        return calendar.dateComponents([.day], from: start, to: end).day ?? 0
    }

    public static func string(from date: Date, template: String, calendar: Calendar = .current,
                              locale: Locale) -> String {
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = locale
        formatter.setLocalizedDateFormatFromTemplate(template)
        return formatter.string(from: date)
    }
}
