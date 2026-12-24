import Foundation
import RightKitPresentation

public typealias AppsAgoWording = ValueAgoWording

/// How times and paths are shown. Times are Unix seconds.
public enum AppsTextFormat {
    /// The path with a user's home folder written as `~`.
    public static func shortPath(_ path: String) -> String {
        path.replacingOccurrences(of: "^/Users/[^/]+", with: "~", options: .regularExpression)
    }

    /// Minutes or hours ago within a day, the month and day after that.
    public static func ago(_ seconds: Int64, now: Date = Date(), wording: AppsAgoWording) -> String {
        ValueFormat.ago(Double(seconds), now: now, wording: wording)
    }

    public static func monthDay(_ seconds: Int64) -> String { ValueFormat.monthDay(Double(seconds)) }

    public static func dateTime(_ seconds: Int64) -> String { ValueFormat.dateTime(Double(seconds)) }
}
