#if os(macOS)
import AppKit

/// Calls back when the accessibility grant may have changed: this process became active, or the
/// system announced a change. For a feature waiting on the grant.
@MainActor
public final class RightKitAXTrustRecheck {
    private var observers: [(center: NotificationCenter, token: NSObjectProtocol)] = []
    private let handler: @MainActor () -> Void

    public init(_ handler: @escaping @MainActor () -> Void) { self.handler = handler }

    public func set(_ on: Bool) {
        guard on else {
            for entry in observers { entry.center.removeObserver(entry.token) }
            observers.removeAll()
            return
        }
        guard observers.isEmpty else { return }
        let retry: @Sendable (Notification) -> Void = { [weak self] _ in
            MainActor.assumeIsolated { self?.handler() }
        }
        let local = NotificationCenter.default
        observers.append((local, local.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main, using: retry)))
        let distributed = DistributedNotificationCenter.default()
        observers.append((distributed, distributed.addObserver(
            forName: Notification.Name("com.apple.accessibility.api"), object: nil, queue: .main, using: retry)))
    }
}
#endif
