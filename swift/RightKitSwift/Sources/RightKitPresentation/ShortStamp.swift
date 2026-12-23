import Foundation

/// When something happened, as a short stamp: the time today, `yesterday`, the weekday within a week,
/// else the month and day. Nil for a date before 2000, which is a missing time.
public enum RightKitShortStamp {
    public static func text(_ date: Date, yesterday: String) -> String? {
        guard date.timeIntervalSince1970 > 946_684_800 else { return nil }
        let calendar = Calendar.current
        if calendar.isDateInToday(date) { return date.formatted(date: .omitted, time: .shortened) }
        if calendar.isDateInYesterday(date) { return yesterday }
        if let days = calendar.dateComponents([.day], from: date, to: .now).day, days < 7 {
            return date.formatted(.dateTime.weekday(.abbreviated))
        }
        return date.formatted(.dateTime.month(.abbreviated).day())
    }
}
