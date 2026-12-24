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

    /// A rate in bytes per second, for example `1.2 MB/s`.
    public static func byteRate(_ bytesPerSecond: Double) -> String {
        bytes(Int64(bytesPerSecond.rounded())) + "/s"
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

/// The words a host supplies for a recent time.
public struct ValueAgoWording: Sendable {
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

/// An elapsed time in its largest whole unit, rounded down. The host words each step.
public enum ElapsedStep: Equatable, Sendable {
    case seconds(Int)
    case minutes(Int)
    case hours(Int)
    case days(Int)

    /// A negative time counts as none.
    public init(seconds: Double) {
        let elapsed = max(0, seconds)
        if elapsed < 60 {
            self = .seconds(Int(elapsed))
        } else if elapsed < 3600 {
            self = .minutes(Int(elapsed / 60))
        } else if elapsed < 86400 {
            self = .hours(Int(elapsed / 3600))
        } else {
            self = .days(Int(elapsed / 86400))
        }
    }
}

extension ValueFormat {
    /// A byte count in steps of 1000, with one decimal under 100: `1.2 GB`, `340 MB`. Unlike `bytes`
    /// it is the same on every platform and locale. `halfUp` rounds the exact binary value times ten,
    /// so 1250 reads `1.3 KB`; otherwise printf rounding applies and it reads `1.2 KB`.
    public static func decimalBytes(_ value: Double, halfUp: Bool = false) -> String {
        let units = ["B", "KB", "MB", "GB", "TB"]
        var number = value
        var index = 0
        while number >= 1000 && index < units.count - 1 {
            number /= 1000
            index += 1
        }
        if number >= 100 || index == 0 { return "\(Int(number.rounded())) \(units[index])" }
        guard halfUp else { return "\(String(format: "%.1f", number)) \(units[index])" }
        let tenths = Int((number * 10).rounded())
        return "\(tenths / 10).\(tenths % 10) \(units[index])"
    }

    /// A change in bytes with its sign, `+1.3 KB` or `−1.3 KB` (a true minus), rounded half up.
    public static func signedBytes(_ value: Int64) -> String {
        "\(value < 0 ? "−" : "+")\(decimalBytes(Double(value.magnitude), halfUp: true))"
    }

    /// The count and its English noun: `1 item`, `2 items`, `2 matches`.
    public static func plural(_ count: Int, _ word: String) -> String {
        if count == 1 { return "\(count) \(word)" }
        let es = ["ch", "sh", "s", "x", "z"].contains { word.hasSuffix($0) }
        return "\(count) \(word)\(es ? "es" : "s")"
    }

    /// A number without a trailing `.0`: `3`, `3.5`.
    public static func trimmed(_ value: Double) -> String {
        Int64(exactly: value).map { String($0) } ?? String(value)
    }

    /// The number and the unit of a formatted amount; the unit is empty when there is none.
    public static func splitUnit(_ text: String) -> (number: String, unit: String) {
        guard let space = text.firstIndex(of: " ") else { return (text, "") }
        return (String(text[text.startIndex..<space]), String(text[text.index(after: space)...]))
    }

    /// A fraction held to 0...1; a value that is not finite reads as 0.
    public static func clamped(_ fraction: Double) -> Double {
        fraction.isFinite ? min(max(fraction, 0), 1) : 0
    }

    /// A whole number with the locale's grouping.
    public static func count(_ value: Int) -> String {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        return formatter.string(from: NSNumber(value: value)) ?? String(value)
    }

    /// Minutes or hours ago within a day, the month and day after that. Times are Unix seconds.
    public static func ago(_ seconds: Double, now: Date = Date(), wording: ValueAgoWording) -> String {
        let elapsed = max(0, now.timeIntervalSince1970 - seconds)
        if elapsed < 90 { return wording.justNow }
        if elapsed < 3600 { return wording.minutes(Int((elapsed / 60).rounded())) }
        if elapsed < 86400 { return wording.hours(Int((elapsed / 3600).rounded())) }
        return monthDay(seconds)
    }

    public static func monthDay(_ seconds: Double) -> String {
        let formatter = DateFormatter()
        formatter.setLocalizedDateFormatFromTemplate("MMMd")
        return formatter.string(from: Date(timeIntervalSince1970: seconds))
    }

    /// The short time of a moment today, with the month and day in front of any other day's.
    public static func timeOrDay(_ seconds: Double) -> String {
        let time = dateTime(seconds, date: false)
        if Calendar.current.isDateInToday(Date(timeIntervalSince1970: seconds)) { return time }
        return "\(monthDay(seconds)), \(time)"
    }

    /// The medium date and the short time, each when asked for.
    public static func dateTime(_ seconds: Double, date: Bool = true, time: Bool = true) -> String {
        let formatter = DateFormatter()
        formatter.dateStyle = date ? .medium : .none
        formatter.timeStyle = time ? .short : .none
        return formatter.string(from: Date(timeIntervalSince1970: seconds))
    }
}
