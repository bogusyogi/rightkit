import Foundation

/// The text of the Claude command line's `/usage` report.
public enum ClaudeUsageText {
    public struct Line: Equatable, Sendable {
        public let kind: String
        public let percent: Double
        public let resetsAt: Date?
    }

    private static let line = try! NSRegularExpression(
        pattern: #"^Current (?:(session)|week \(([^)]+)\)):\s*(\d+)%\s*used(?:\s*·\s*resets\s*(.+?))?\s*$"#,
        options: [.anchorsMatchLines]
    )

    /// One entry per window kind, in the order printed.
    public static func lines(in text: String, now: Date = Date()) -> [Line] {
        let range = NSRange(text.startIndex..., in: text)
        var lines: [Line] = []

        for match in line.matches(in: text, range: range) {
            func group(_ index: Int) -> String? {
                guard let r = Range(match.range(at: index), in: text) else { return nil }
                return String(text[r])
            }
            guard let percent = group(3).flatMap(Double.init) else { continue }

            let kind = group(1) != nil ? "session" : Self.kind(forWeek: group(2) ?? "")
            guard !lines.contains(where: { $0.kind == kind }) else { continue }

            lines.append(Line(kind: kind, percent: percent,
                              resetsAt: group(4).flatMap { Self.resetDate(from: $0, now: now) }))
        }
        return lines
    }

    public static func plan(in text: String) -> String? {
        let head = text.split(whereSeparator: \.isNewline).prefix(4).joined(separator: "\n")
        for phrase in ["Max 20x", "Max 5x", "extra usage", "Max", "Pro", "Team"] {
            if let match = head.range(of: phrase, options: .caseInsensitive) {
                if phrase == "Max", head.range(of: "Max 5x", options: .caseInsensitive) != nil
                    || head.range(of: "Max 20x", options: .caseInsensitive) != nil {
                    continue
                }
                return String(head[match])
            }
        }
        return nil
    }

    private static func kind(forWeek text: String) -> String {
        let name = text.lowercased() == "all models"
            ? "all"
            : text.lowercased().replacingOccurrences(of: " ", with: "_")
        return "weekly_\(name)"
    }

    public static func resetDate(from text: String, now: Date) -> Date? {
        var stamp = text.trimmingCharacters(in: .whitespaces)
        var zone = TimeZone.current

        if let open = stamp.lastIndex(of: "("), stamp.hasSuffix(")") {
            let name = String(stamp[stamp.index(after: open)...].dropLast())
            zone = TimeZone(identifier: name) ?? zone
            stamp = String(stamp[..<open]).trimmingCharacters(in: .whitespaces)
        }
        stamp = stamp.replacingOccurrences(of: "am", with: "AM")
            .replacingOccurrences(of: "pm", with: "PM")

        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = zone

        guard let parsed = ["MMM d 'at' h:mma", "MMM d 'at' ha"]
            .lazy
            .compactMap({ format -> Date? in
                formatter.dateFormat = format
                return formatter.date(from: stamp)
            })
            .first
        else { return nil }

        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        var parts = calendar.dateComponents([.month, .day, .hour, .minute], from: parsed)
        let thisYear = calendar.component(.year, from: now)

        return [thisYear - 1, thisYear, thisYear + 1].compactMap { year -> Date? in
            parts.year = year
            return calendar.date(from: parts)
        }.min { abs($0.timeIntervalSince(now)) < abs($1.timeIntervalSince(now)) }
    }
}
