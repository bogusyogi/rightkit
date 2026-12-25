#if os(macOS)
import AppKit
import Combine

/// Follows the window that shows a host's published state, and says when what was published may be out
/// of date: the window said it is visible, or this app or the window's app became active.
@MainActor
public final class RightKitViewerWatch {
    public let lease: RightKitViewerLease
    private let visibleName: String
    private let hiddenName: String
    private let viewerBundleID: String
    private let stale: (_ urgent: Bool) -> Void
    private var observers = Set<AnyCancellable>()

    /// `visibleName` and `hiddenName` are the Darwin notifications the window posts. `urgent` is true
    /// when somebody is about to look.
    public init(
        visibleName: String, hiddenName: String, viewerBundleID: String,
        lease: RightKitViewerLease = RightKitViewerLease(), stale: @escaping (_ urgent: Bool) -> Void
    ) {
        self.visibleName = visibleName
        self.hiddenName = hiddenName
        self.viewerBundleID = viewerBundleID
        self.lease = lease
        self.stale = stale
    }

    public var isVisible: Bool { lease.isVisible }

    public func start() {
        RightKitDarwinNotify.observe(visibleName) { [weak self] in
            guard let self else { return }
            self.lease.renew { self.stale(true) }
        }
        RightKitDarwinNotify.observe(hiddenName) { [weak self] in self?.lease.end() }
        NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)
            .sink { [weak self] _ in self?.stale(false) }
            .store(in: &observers)
        NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didActivateApplicationNotification)
            .receive(on: RunLoop.main)
            .sink { [weak self] notification in
                let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
                if let self, app?.bundleIdentifier == self.viewerBundleID { self.stale(true) }
            }
            .store(in: &observers)
    }

    public func stop() {
        lease.stop()
        observers.removeAll()
    }
}
#endif
