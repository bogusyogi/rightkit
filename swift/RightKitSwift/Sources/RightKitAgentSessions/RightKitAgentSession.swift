import Combine
import Foundation

/// One agent session as a notch or menu shows it.
public struct RightKitAgentSession: Identifiable, Equatable, Sendable, RightKitWatchedSession {
    public typealias State = RightKitSessionRunState

    public let id: String
    public let name: String
    public let detail: String
    public let state: State
    public let waitingFor: String?
    public let since: Date
    public let processID: pid_t?

    public init(
        id: String,
        name: String,
        detail: String,
        state: State,
        waitingFor: String?,
        since: Date,
        processID: pid_t? = nil
    ) {
        self.id = id
        self.name = name
        self.detail = detail
        self.state = state
        self.waitingFor = waitingFor
        self.since = since
        self.processID = processID
    }

    public var runState: RightKitSessionRunState { state }

    /// The line under the name: what a waiting session waits for, else its detail.
    public var shownDetail: String {
        if state == .waiting, let waitingFor, !waitingFor.isEmpty { return waitingFor }
        return detail
    }
}

@MainActor
public protocol RightKitAgentActivityMonitor: AnyObject {
    var sessions: [RightKitAgentSession] { get }
    var sessionsPublisher: AnyPublisher<[RightKitAgentSession], Never> { get }
    func start()
    func stop()
}

/// How fast a monitor polls, and the notification that asks it to read again. The host shortens the
/// interval while somebody is looking.
public struct RightKitActivityCadence {
    public var seconds: @MainActor (TimeInterval) -> TimeInterval
    public var revealed: Notification.Name

    public init(revealed: Notification.Name,
                seconds: @escaping @MainActor (TimeInterval) -> TimeInterval) {
        self.revealed = revealed
        self.seconds = seconds
    }
}

/// Whether somebody sees the host's surface. Posts `revealed` each time it comes into view.
@MainActor
public final class RightKitRevealFlag {
    public let revealed: Notification.Name
    public var isVisible = false {
        didSet {
            if isVisible, !oldValue { NotificationCenter.default.post(name: revealed, object: nil) }
        }
    }

    public init(revealed: Notification.Name) {
        self.revealed = revealed
    }
}

public enum RightKitActivityLease {
    /// The poll interval: at most a second while the host is `visible` or a file in `folder` is fresh.
    public static func seconds(
        base: TimeInterval, visible: Bool, in folder: @autoclosure () -> URL, ttl: TimeInterval = 10
    ) -> TimeInterval {
        visible || isHeld(in: folder(), ttl: ttl) ? min(base, 1) : base
    }

    /// True while any file in `folder` was touched less than `ttl` seconds ago.
    public static func isHeld(in folder: URL, ttl: TimeInterval = 10, now: Date = Date()) -> Bool {
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: folder.path) else { return false }
        for name in names {
            let path = folder.appendingPathComponent(name).path
            if let modified = (try? FileManager.default.attributesOfItem(atPath: path))?[.modificationDate] as? Date,
               now.timeIntervalSince(modified) < ttl {
                return true
            }
        }
        return false
    }
}
