import Foundation

extension ValueFormat {
    /// The abbreviated date and the shortened time of a moment in Unix seconds, in the user's locale.
    public static func abbreviatedDateTime(_ seconds: Double) -> String {
        Date(timeIntervalSince1970: seconds).formatted(date: .abbreviated, time: .shortened)
    }

    /// The hour and minute of a millisecond timestamp, in the user's locale.
    public static func hourMinute(ms: Double) -> String {
        let formatter = DateFormatter()
        formatter.setLocalizedDateFormatFromTemplate("jmm")
        return formatter.string(from: date(ms: ms))
    }

    /// A named set of usage limits on one line: `label: name 40%, other 2%`, then the age the host words.
    /// With no limit read it is `label: noReading`.
    public static func limitsLine(
        _ label: String, limits: [(name: String, usedPercent: Double)], noReading: String, ageSuffix: String?
    ) -> String {
        guard !limits.isEmpty else { return "\(label): \(noReading)" }
        let read = limits.map { "\($0.name) \(Int($0.usedPercent.rounded()))%" }.joined(separator: ", ")
        return "\(label): \(read)\(ageSuffix ?? "")"
    }
}
