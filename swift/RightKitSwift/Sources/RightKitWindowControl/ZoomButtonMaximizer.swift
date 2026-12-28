#if os(macOS)
import AppKit
import ApplicationServices
import os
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
    private static let logger = Logger(subsystem: "rightkit", category: "zoom-button")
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

    private let report: (@Sendable (String, [String: Int]) -> Void)?

    /// `report` hears `zoom_button.over_budget` (with `elapsed_ms`) when a click near a zoom button kept
    /// the system behaviour because Accessibility answered too slowly. Without it, the system log does.
    /// It runs on the event tap's thread.
    public init(queueLabel: String = "rightkit.zoom-button.windows",
                report: (@Sendable (String, [String: Int]) -> Void)? = nil) {
        self.report = report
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

        let budget = AccessibilityBudget(total: Self.checkBudget, perCall: UInt64(Self.messageTimeout * 1_000_000_000),
                                         started: DispatchTime.now().uptimeNanoseconds)
        let window = zoomButtonWindow(of: top.pid, at: location, budget: budget)
        let now = DispatchTime.now().uptimeNanoseconds
        let overBudget = window == nil ? budget.timeout(at: now) == nil : now - budget.started >= budget.total
        guard !overBudget else {
            overBudgetClick(elapsedMs: Int((now - budget.started) / 1_000_000))
            return nil
        }
        // The calls above may have left a shorter bound than the one the toggle is given.
        window?.setMessagingTimeout(Self.messageTimeout)
        return window
    }

    /// Each call is bounded by what is left of `budget`; nil also when nothing is left for the next one.
    private func zoomButtonWindow(of pid: pid_t, at location: CGPoint,
                                  budget: AccessibilityBudget) -> RightKitAXElement? {
        func bound(_ element: RightKitAXElement) -> Bool {
            guard let timeout = budget.timeout(at: DispatchTime.now().uptimeNanoseconds) else { return false }
            element.setMessagingTimeout(timeout)
            return true
        }
        let application = RightKitAXElement.application(pid: pid)
        guard bound(application), let hit = application.element(atPosition: location),
              bound(hit), hit.string("AXRole") == "AXButton",
              bound(hit), hit.string("AXSubrole") == "AXZoomButton",
              bound(hit), let window = hit.element("AXParent") ?? (bound(hit) ? hit.element("AXWindow") : nil),
              bound(window), window.string("AXRole") == "AXWindow", window.pid == pid,
              bound(window), window.isFullScreen != true,
              bound(window), window.isSettable("AXSize"),
              bound(window), window.isSettable("AXPosition")
        else { return nil }
        return window
    }

    private func overBudgetClick(elapsedMs: Int) {
        if let report {
            report("zoom_button.over_budget", ["elapsed_ms": elapsedMs])
        } else {
            Self.logger.notice("zoom_button.over_budget elapsed_ms=\(elapsedMs, privacy: .public): the click kept the system behaviour")
        }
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
