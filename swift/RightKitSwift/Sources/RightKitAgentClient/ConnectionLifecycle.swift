#if !os(watchOS)
import Foundation

public enum ConnectionLifecycleState: Equatable, Sendable {
    case idle
    case connecting
    case online
    case offline(String)
    case unauthorized
    case cancelled

    public var isOnline: Bool { self == .online }
}

public enum ConnectionRetryBackoff {
    public static let initialDelay: TimeInterval = 1
    public static let maximumDelay: TimeInterval = 30

    public static func delay(
        forAttempt attempt: Int,
        initial: TimeInterval = initialDelay,
        maximum: TimeInterval = maximumDelay
    ) -> TimeInterval {
        guard attempt > 0 else { return 0 }
        let floor = max(0, initial)
        let ceiling = max(floor, maximum)
        var result = floor
        guard attempt > 1 else { return result }
        for _ in 1..<attempt {
            result = min(result * 2, ceiling)
            if result == ceiling { break }
        }
        return result
    }
}

public enum ConnectionBackgroundLinger {
    public static let maximumDuration: TimeInterval = 25

    public static func boundedDuration(_ requested: TimeInterval) -> TimeInterval {
        min(max(0, requested), maximumDuration)
    }
}
#endif
