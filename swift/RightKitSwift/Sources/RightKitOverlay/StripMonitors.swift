#if os(macOS)
import AppKit

/// Everything watched while a summoned strip is up: its keys, clicks outside it, the pointer, another
/// app coming forward, the screen locking and a slow clock.
@MainActor
public final class RightKitStripMonitors {
    public struct Handlers: Sendable {
        /// True when the key was used.
        public var key: @MainActor (NSEvent) -> Bool
        public var mouseDownOutside: @MainActor () -> Void
        public var pointerMoved: @MainActor () -> Void
        /// Another app came forward or the screen locked.
        public var left: @MainActor () -> Void
        public var tick: @MainActor () -> Void

        public init(key: @escaping @MainActor (NSEvent) -> Bool,
                    mouseDownOutside: @escaping @MainActor () -> Void,
                    pointerMoved: @escaping @MainActor () -> Void,
                    left: @escaping @MainActor () -> Void,
                    tick: @escaping @MainActor () -> Void) {
            self.key = key
            self.mouseDownOutside = mouseDownOutside
            self.pointerMoved = pointerMoved
            self.left = left
            self.tick = tick
        }
    }

    private var keyMonitor: Any?
    private var mouseMonitors: [Any] = []
    private var observers: [NSObjectProtocol] = []
    private var clock: Timer?

    public init() {}

    public func install(tickEvery: TimeInterval, _ handlers: Handlers) {
        remove()
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            handlers.key(event) ? nil : event
        }
        if let down = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown], handler: { _ in
            handlers.mouseDownOutside()
        }) { mouseMonitors.append(down) }
        let moved: (NSEvent) -> Void = { _ in handlers.pointerMoved() }
        if let global = NSEvent.addGlobalMonitorForEvents(matching: .mouseMoved, handler: moved) { mouseMonitors.append(global) }
        if let local = NSEvent.addLocalMonitorForEvents(matching: .mouseMoved, handler: { event in moved(event); return event }) {
            mouseMonitors.append(local)
        }
        let workspace = NSWorkspace.shared.notificationCenter
        observers.append(workspace.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
                                               object: nil, queue: .main) { note in
            let app = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication
            let other = app.map { $0.processIdentifier != ProcessInfo.processInfo.processIdentifier } ?? false
            MainActor.assumeIsolated { if other { handlers.left() } }
        })
        observers.append(DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("com.apple.screenIsLocked"), object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { handlers.left() }
        })
        clock = Timer.scheduledTimer(withTimeInterval: tickEvery, repeats: true) { _ in
            MainActor.assumeIsolated { handlers.tick() }
        }
    }

    public func remove() {
        if let keyMonitor { NSEvent.removeMonitor(keyMonitor) }
        keyMonitor = nil
        for monitor in mouseMonitors { NSEvent.removeMonitor(monitor) }
        mouseMonitors = []
        for observer in observers {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
            DistributedNotificationCenter.default().removeObserver(observer)
        }
        observers = []
        clock?.invalidate()
        clock = nil
    }
}

/// Takes a strip panel down: it gives up key at once and leaves the screen after its closing animation.
@MainActor
public final class RightKitStripRetirement {
    private let delay: TimeInterval
    private var pending: DispatchWorkItem?

    public init(delay: TimeInterval) {
        self.delay = delay
    }

    public func cancel() {
        pending?.cancel()
        pending = nil
    }

    /// `below` is the window the panel stays ordered under.
    public func retire(_ panel: RightKitOverlayPanel?, below window: NSWindow?,
                       stillClosed: @escaping @MainActor () -> Bool) {
        if let panel {
            panel.allowsKey = false
            if panel.isKeyWindow {
                panel.orderOut(nil)
                panel.orderFrontRegardless()
                if let window { panel.order(.below, relativeTo: window.windowNumber) }
            }
        }
        let work = DispatchWorkItem { [weak self, weak panel] in
            MainActor.assumeIsolated {
                guard stillClosed() else { return }
                panel?.orderOut(nil)
                self?.pending = nil
            }
        }
        pending = work
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    }
}
#endif
