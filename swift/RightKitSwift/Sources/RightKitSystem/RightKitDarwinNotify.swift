import Foundation

#if os(macOS)
/// Posts and observes data-free Darwin notification names on the main actor, one handler per name.
/// Any process of the machine may post a name, so a notification is never authorization.
@MainActor
public enum RightKitDarwinNotify {
    private static var handlers: [String: () -> Void] = [:]

    public static func post(_ name: String) {
        CFNotificationCenterPostNotification(
            CFNotificationCenterGetDarwinNotifyCenter(),
            CFNotificationName(name as CFString), nil, nil, true)
    }

    public static func observe(_ name: String, _ handler: @escaping () -> Void) {
        handlers[name] = handler
        CFNotificationCenterAddObserver(
            CFNotificationCenterGetDarwinNotifyCenter(), nil,
            { _, _, cfName, _, _ in
                guard let raw = cfName?.rawValue else { return }
                let key = raw as String
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { RightKitDarwinNotify.handlers[key]?() }
                }
            },
            name as CFString, nil, .deliverImmediately)
    }
}

/// Tracks whether somebody is looking at what this process publishes: each `renew` keeps the lease
/// for `duration`, and while it is held `onTick` runs.
@MainActor
public final class RightKitViewerLease {
    private let duration: TimeInterval
    private let tick: TimeInterval
    private var until = Date.distantPast
    private var wasVisible = false
    private var timer: Timer?
    public var onChange: (@MainActor (Bool) -> Void)?
    public var onTick: (@MainActor () -> Void)?

    public nonisolated init(duration: TimeInterval = 6, tick: TimeInterval = 2) {
        self.duration = duration
        self.tick = tick
    }

    public var isVisible: Bool { until > Date() }

    /// `resumed` runs first when the lease had lapsed, before `onChange`.
    public func renew(resumed: () -> Void = {}) {
        let wasHidden = until < Date()
        until = Date().addingTimeInterval(duration)
        if wasHidden { resumed() }
        changed()
    }

    public func end() {
        until = .distantPast
        changed()
    }

    public func stop() {
        timer?.invalidate()
    }

    private func changed() {
        let visible = isVisible
        guard visible != wasVisible else { return }
        wasVisible = visible
        onChange?(visible)
        if visible {
            startTimer()
        } else {
            timer?.invalidate()
            timer = nil
        }
    }

    private func startTimer() {
        guard timer == nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: tick, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.changed()
                guard self.isVisible else { return }
                self.onTick?()
            }
        }
    }
}
#endif
