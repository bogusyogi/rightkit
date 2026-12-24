import Foundation

/// The words the Windows relative-time fallback puts around a count. The host supplies them in its
/// own language; the non-Windows path uses the system's localized formatter and ignores them.
public struct ValueFormatWords: Sendable, Equatable {
    public let seconds: String
    public let minutes: String
    public let hours: String
    public let day: String
    public let days: String
    public let weeks: String
    /// The suffix for a past time, for example `ago`.
    public let ago: String
    /// The prefix for a future time, for example `in`.
    public let inPrefix: String

    public init(
        seconds: String, minutes: String, hours: String, day: String, days: String, weeks: String,
        ago: String, inPrefix: String
    ) {
        self.seconds = seconds
        self.minutes = minutes
        self.hours = hours
        self.day = day
        self.days = days
        self.weeks = weeks
        self.ago = ago
        self.inPrefix = inPrefix
    }
}

/// Byte counts, percentages, relative times and millisecond timestamps, as the hubs show them.
/// Pure formatting; the host decides where the text goes.
public enum ValueFormat {
    /// A byte count in the file style of `ByteCountFormatter`, for example `1.2 GB`.
    public static func bytes(_ value: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: value, countStyle: .file)
    }

    /// A fraction as a whole percentage, for example `0.456` as `46%`.
    public static func percent(_ fraction: Double) -> String {
        "\(Int((fraction * 100).rounded()))%"
    }

    /// An amount with the sign of its currency, or its code when it has no sign here.
    public static func money(_ value: Double, currency: String) -> String {
        let symbol = switch currency.uppercased() {
        case "CNY", "RMB", "JPY": "¥"
        case "USD": "$"
        case "EUR": "€"
        default: "\(currency) "
        }
        return "\(symbol)\(String(format: "%.2f", locale: Locale(identifier: "en_US_POSIX"), value))"
    }

    /// A date as a short relative phrase. Windows has no system formatter here, so it builds the
    /// phrase from `words`; other platforms use `RelativeDateTimeFormatter`.
    public static func relative(_ date: Date, now: Date = Date(), words: ValueFormatWords) -> String {
        #if os(Windows)
        let seconds = Int(now.timeIntervalSince(date))
        let past = seconds >= 0
        let span = abs(seconds)
        let (value, unit): (Int, String) =
            span < 60 ? (span, words.seconds) : span < 3600 ? (span / 60, words.minutes) : span < 86_400 ? (span / 3600, words.hours)
            : span < 604_800 ? (span / 86_400, span / 86_400 == 1 ? words.day : words.days)
            : (span / 604_800, words.weeks)
        return past ? "\(value) \(unit) \(words.ago)" : "\(words.inPrefix) \(value) \(unit)"
        #else
        _ = words
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .short
        return formatter.localizedString(for: date, relativeTo: now)
        #endif
    }

    /// A millisecond timestamp as a date.
    public static func date(ms: Double) -> Date { Date(timeIntervalSince1970: ms / 1000) }
}
