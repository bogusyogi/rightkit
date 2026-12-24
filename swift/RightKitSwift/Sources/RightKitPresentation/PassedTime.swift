import Foundation

/// Whole minutes, hours or days since something happened. The host words each step.
public enum RightKitPassedTime: Equatable, Sendable {
    case justNow
    case minutes(Int)
    case hours(Int)
    case days(Int)

    public init(since then: Date, now: Date = Date()) {
        let seconds = max(0, now.timeIntervalSince(then))
        if seconds < 60 {
            self = .justNow
        } else if seconds < 3_600 {
            self = .minutes(Int(seconds / 60))
        } else if seconds < 86_400 {
            self = .hours(Int(seconds / 3_600))
        } else {
            self = .days(Int(seconds / 86_400))
        }
    }
}
