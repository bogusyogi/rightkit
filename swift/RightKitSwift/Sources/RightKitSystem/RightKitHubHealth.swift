#if os(macOS)
import Foundation

/// How a hub process says why it stopped.
public enum RightKitHubExit {
    /// It would not be started by this parent.
    public static let spawnerRejected: Int32 = 76
    /// It could not open the record of the person's agreement; starting it again will not help.
    public static let agreementUnavailable: Int32 = 79
}

/// The health checks a host runs on its hub and on the engine while it supervises them.
public struct RightKitHubHealth {
    /// How long a hub that kept exiting is left alone.
    public static let latchCooldown: TimeInterval = 600
    private static let stallLogGap: TimeInterval = 60

    private var heartbeat: RightKitHeartbeatWatch
    private let engineRecord: URL
    private let sharingState: URL
    private var stallLoggedAt = Date.distantPast

    /// `chatBeat` is the file the hub's chat relay writes, `sharingState` the file that says whether
    /// chat is switched off.
    public init(chatBeat: URL, sharingState: URL, engineRecord: URL, hubSuffix: String) {
        heartbeat = RightKitHeartbeatWatch(file: chatBeat, executableSuffix: hubSuffix)
        self.engineRecord = engineRecord
        self.sharingState = sharingState
    }

    /// Seconds a request has been stalled in the engine, at most once a minute.
    public mutating func engineStallToReport(now: Date = Date()) -> Int? {
        guard now.timeIntervalSince(stallLoggedAt) >= Self.stallLogGap,
              let seconds = RightKitResidentRecords.stallSeconds(file: engineRecord) else { return nil }
        stallLoggedAt = now
        return seconds
    }

    /// Whether a running hub's chat has stopped beating; `.fine` while chat is switched off.
    public mutating func chatVerdict(hubRunning: Bool) -> RightKitHeartbeatWatch.Verdict {
        guard hubRunning, !RightKitResidentRecords.isOff("chat", file: sharingState) else { return .fine }
        return heartbeat.check()
    }
}
#endif
