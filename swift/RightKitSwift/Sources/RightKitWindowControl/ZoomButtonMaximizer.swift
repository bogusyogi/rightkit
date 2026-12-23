#if os(macOS)
import AppKit
import ApplicationServices
import RightKitAccessibility
import RightKitHotkeys
import RightKitOverlay

/// Turns a click on a window's zoom button into maximize and restore instead of full screen.
/// Feed it left mouse down and up from an event tap; Option-click keeps the system behaviour.
public final class RightKitZoomButtonMaximizer: @unchecked Sendable {
    private struct OnScreenWindow {
        let pid: pid_t
        let layer: Int
        let bounds: CGRect
    }

    private static let buttonCorner = CGSize(width: 80, height: 30)
    private static let messageTimeout: Float = 0.05
    private static let checkBudget: UInt64 = 120_000_000
    private static let idleStop: TimeInterval = 60
    private static let captureBundles: Set<String> = ["com.apple.screencaptureui", "com.apple.screencapture"]
    private static let captureOwners: Set<String> = ["screencaptureui", "screencapture"]

    private let lock = NSLock()
    private var swallowingMouseUp = false
    private var windows: [OnScreenWindow] = []
    private var captureUp = false
    private var lastClick: TimeInterval = 0
    private var timer: DispatchSourceTimer?
    private var activation: NSObjectProtocol?
    private var refreshQueued = false
    private let refreshQueue: DispatchQueue

    public init(queueLabel: String = "rightkit.zoom-button.windows") {
        refreshQueue = DispatchQueue(label: queueLabel, qos: .userInitiated)
    }

    public func handle(_ type: CGEventType, _ event: CGEvent) -> RightKitTapDecision {
        switch type {
        case .leftMouseDown:
            keepFresh()
            guard !event.flags.contains(.maskAlternate),
                  let window = zoomButtonWindow(at: event.location)
            else { return .pass }
            lock.lock(); swallowingMouseUp = true; lock.unlock()
            DispatchQueue.main.async { [weak self] in self?.toggle(window) }
            return .swallow
        case .leftMouseUp:
            scheduleRefresh()
            lock.lock(); defer { lock.unlock() }
            guard swallowingMouseUp else { return .pass }
            swallowingMouseUp = false
            return .swallow
        default:
            return .pass
        }
    }

    public func reset() {
        lock.lock()
        swallowingMouseUp = false
        let stopped = timer, observer = activation
        timer = nil; activation = nil
        windows = []; captureUp = false
        lock.unlock()
        stopped?.cancel()
        if let observer { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
    }

    private func zoomButtonWindow(at location: CGPoint) -> RightKitAXElement? {
        lock.lock(); let list = windows, capture = captureUp; lock.unlock()
        guard !capture,
              let top = list.first(where: { $0.bounds.contains(location) }),
              top.layer == 0,
              top.pid != ProcessInfo.processInfo.processIdentifier,
              CGRect(origin: top.bounds.origin, size: Self.buttonCorner).contains(location)
        else { return nil }

        let started = DispatchTime.now().uptimeNanoseconds
        let inBudget = { DispatchTime.now().uptimeNanoseconds - started < Self.checkBudget }
        guard let hit = RightKitAXElement.application(pid: top.pid, messagingTimeout: Self.messageTimeout).element(atPosition: location) else { return nil }
        hit.setMessagingTimeout(Self.messageTimeout)
        guard hit.string("AXRole") == "AXButton",
              hit.string("AXSubrole") == "AXZoomButton", inBudget(),
              let window = hit.element("AXParent") ?? hit.element("AXWindow")
        else { return nil }
        window.setMessagingTimeout(Self.messageTimeout)
        guard window.string("AXRole") == "AXWindow", window.pid == top.pid, inBudget() else { return nil }
        guard window.isFullScreen != true, inBudget() else { return nil }
        guard window.isSettable("AXSize"), window.isSettable("AXPosition"), inBudget() else { return nil }
        return window
    }

    private func keepFresh() {
        let now = ProcessInfo.processInfo.systemUptime
        lock.lock()
        lastClick = now
        let start = timer == nil
        var fresh: DispatchSourceTimer?
        if start {
            let source = DispatchSource.makeTimerSource(queue: refreshQueue)
            source.schedule(deadline: .now(), repeating: 0.5, leeway: .milliseconds(100))
            source.setEventHandler { [weak self] in self?.tick() }
            timer = source
            fresh = source
        }
        lock.unlock()
        guard let fresh else { return }
        fresh.resume()
        let observer = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: nil
        ) { [weak self] _ in self?.scheduleRefresh() }
        lock.lock()
        if timer === fresh, activation == nil {
            activation = observer
            lock.unlock()
        } else {
            lock.unlock()
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
        }
    }

    private func scheduleRefresh() {
        lock.lock()
        let due = !refreshQueued && timer != nil
        if due { refreshQueued = true }
        lock.unlock()
        guard due else { return }
        refreshQueue.async { [weak self] in self?.refresh() }
    }

    private func tick() {
        lock.lock()
        let idle = ProcessInfo.processInfo.systemUptime - lastClick > Self.idleStop
        let stopped = idle ? timer : nil
        let observer = idle ? activation : nil
        if idle { timer = nil; activation = nil }
        lock.unlock()
        guard idle else { refresh(); return }
        stopped?.cancel()
        if let observer { NSWorkspace.shared.notificationCenter.removeObserver(observer) }
    }

    private func refresh() {
        lock.lock(); refreshQueued = false; lock.unlock()
        var list: [OnScreenWindow] = []
        var capture = false
        for record in RightKitOverlayFullScreen.onScreenWindowRecords() {
            if let owner = record.ownerName, Self.captureOwners.contains(owner) {
                capture = true
            }
            if (record.alpha ?? 1) <= 0 { continue }
            list.append(OnScreenWindow(pid: record.pid, layer: record.layer ?? 0, bounds: record.bounds))
        }
        if let front = NSWorkspace.shared.frontmostApplication?.bundleIdentifier,
           Self.captureBundles.contains(front) {
            capture = true
        }
        lock.lock()
        if timer != nil { windows = list; captureUp = capture }
        lock.unlock()
    }

    private func toggle(_ window: RightKitAXElement) {
        RightKitWindowActions.toggleMaximize(window)
    }
}
#endif
