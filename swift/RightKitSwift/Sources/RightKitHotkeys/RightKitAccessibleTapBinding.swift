#if os(macOS)
import AppKit
import RightKitAccessibility

/// Keeps one handler registered on an event tap while the host wants it. Without Accessibility it
/// waits, and tries again when the app becomes active or the Accessibility setting changes.
@MainActor
public final class RightKitAccessibleTapBinding {
    private let hub: RightKitWatchedEventTap
    private let priority: Int
    private let handler: () -> RightKitTapHandler
    private var token: RightKitEventTapToken?
    private var observers: [(center: NotificationCenter, token: NSObjectProtocol)] = []

    /// Asked again after trust changes. Return false to detach.
    public var isWanted: () -> Bool = { false }
    public var onDetach: (() -> Void)?

    public init(hub: RightKitWatchedEventTap, priority: Int, handler: @escaping () -> RightKitTapHandler) {
        self.hub = hub
        self.priority = priority
        self.handler = handler
    }

    public func refresh() {
        guard isWanted() else {
            setRecheck(false)
            detach()
            return
        }
        if token != nil { setRecheck(false); return }
        guard RightKitAXTrust.isTrusted(), hub.start() else { setRecheck(true); return }
        setRecheck(false)
        token = hub.register(priority: priority, handler: handler())
    }

    private func detach() {
        if let token { hub.unregister(token) }
        token = nil
        hub.stop()
        onDetach?()
    }

    private func setRecheck(_ on: Bool) {
        if on {
            guard observers.isEmpty else { return }
            let retry: @Sendable (Notification) -> Void = { [weak self] _ in
                MainActor.assumeIsolated { self?.refresh() }
            }
            let local = NotificationCenter.default
            observers.append((local, local.addObserver(
                forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main, using: retry)))
            let distributed = DistributedNotificationCenter.default()
            observers.append((distributed, distributed.addObserver(
                forName: Notification.Name("com.apple.accessibility.api"), object: nil, queue: .main,
                using: retry)))
        } else {
            for entry in observers { entry.center.removeObserver(entry.token) }
            observers.removeAll()
        }
    }
}
#endif
