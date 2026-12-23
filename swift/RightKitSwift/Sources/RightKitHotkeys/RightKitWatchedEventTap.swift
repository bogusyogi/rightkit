import Foundation
#if os(macOS)
import AppKit
import CoreGraphics

/// Runs an action on the main queue when the Mac comes back: after wake, when this session becomes
/// active again and when the screen is unlocked. Hold the instance for as long as the action is wanted.
public final class RightKitSystemReturn: NSObject {
    private let action: @Sendable () -> Void

    public init(_ action: @escaping @Sendable () -> Void) {
        self.action = action
        super.init()
        let workspace = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didWakeNotification, NSWorkspace.sessionDidBecomeActiveNotification] {
            workspace.addObserver(self, selector: #selector(returned), name: name, object: nil)
        }
        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(returned), name: Notification.Name("com.apple.screenIsUnlocked"),
            object: nil, suspensionBehavior: .deliverImmediately)
    }

    deinit {
        NSWorkspace.shared.notificationCenter.removeObserver(self)
        DistributedNotificationCenter.default().removeObserver(self)
    }

    @objc private func returned() {
        DispatchQueue.main.async { [action] in action() }
    }
}

/// How long the handlers of a tap took over one window.
public struct RightKitTapSlowness: Equatable, Sendable {
    public let maxMicros: Int
    public let averageMicros: Int
    public let events: Int
}

/// Handler time per window. A window is reported only when its slowest call passed the threshold.
public struct RightKitTapLatency: Sendable {
    private let window: UInt64
    private let threshold: UInt64
    private var events = 0
    private var total: UInt64 = 0
    private var slowest: UInt64 = 0
    private var since: UInt64 = 0

    public init(windowNanoseconds: UInt64 = 60_000_000_000, thresholdNanoseconds: UInt64 = 5_000_000) {
        window = windowNanoseconds
        threshold = thresholdNanoseconds
    }

    public mutating func note(spent: UInt64, now: UInt64) -> RightKitTapSlowness? {
        if since == 0 { since = now }
        events += 1
        total &+= spent
        slowest = max(slowest, spent)
        guard now &- since >= window else { return nil }
        let report = slowest > threshold
            ? RightKitTapSlowness(maxMicros: Int(slowest / 1_000),
                                  averageMicros: Int(total / UInt64(events) / 1_000),
                                  events: events)
            : nil
        events = 0
        total = 0
        slowest = 0
        since = now
        return report
    }
}

/// What the host may want to log about a watched tap.
public enum RightKitEventTapNotice: Equatable, Sendable {
    /// macOS turned the tap off and it was switched back on.
    case reenabled(byTimeout: Bool)
    /// The tap could not be created again after the Mac came back.
    case lost
    case slow(RightKitTapSlowness)
}

/// A ``RightKitEventTapHub`` that is created again when the Mac comes back, while any handler is
/// registered, and that times its handlers.
public final class RightKitWatchedEventTap: @unchecked Sendable {
    private let hub: RightKitEventTapHub
    private let onNotice: @Sendable (RightKitEventTapNotice) -> Void

    private let lock = NSLock()
    private var registered: Set<RightKitEventTapToken> = []
    private var latency = RightKitTapLatency()
    private var returnWatch: RightKitSystemReturn?

    public init(
        location: CGEventTapLocation, events: [CGEventType],
        onNotice: @escaping @Sendable (RightKitEventTapNotice) -> Void
    ) {
        self.onNotice = onNotice
        hub = RightKitEventTapHub(location: location, events: events, onTapDisabled: { byTimeout in
            onNotice(.reenabled(byTimeout: byTimeout))
        })
    }

    public var isRunning: Bool { hub.isRunning }

    public func register(priority: Int, handler: @escaping RightKitTapHandler) -> RightKitEventTapToken {
        let token = hub.register(priority: priority) { [weak self] type, event in
            let started = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
            let decision = handler(type, event)
            self?.noteLatency(since: started)
            return decision
        }
        lock.lock()
        registered.insert(token)
        lock.unlock()
        return token
    }

    public func unregister(_ token: RightKitEventTapToken) {
        hub.unregister(token)
        lock.lock()
        registered.remove(token)
        lock.unlock()
    }

    /// False when macOS refuses the tap. Never prompts.
    @discardableResult
    public func start() -> Bool {
        if isRunning { return true }
        guard hub.start() else { return false }
        let watch = RightKitSystemReturn { [weak self] in self?.recreateTap() }
        lock.lock(); returnWatch = watch; lock.unlock()
        return true
    }

    public func stop() {
        lock.lock(); returnWatch = nil; lock.unlock()
        hub.stop()
    }

    private func recreateTap() {
        lock.lock()
        let wanted = returnWatch != nil && !registered.isEmpty
        lock.unlock()
        guard wanted else { return }
        hub.stop()
        if !hub.start() { onNotice(.lost) }
    }

    private func noteLatency(since started: UInt64) {
        let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        lock.lock()
        let report = latency.note(spent: now &- started, now: now)
        lock.unlock()
        if let report { onNotice(.slow(report)) }
    }
}
#endif
