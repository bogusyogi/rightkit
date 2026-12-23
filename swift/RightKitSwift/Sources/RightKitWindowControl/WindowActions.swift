#if os(macOS)
import AppKit
import ApplicationServices
import RightKitAccessibility

/// Applies a ``RightKitWindowAction`` to a window through Accessibility and remembers the frame it
/// replaced, so `restore` and a second maximize put it back.
public enum RightKitWindowActions {
    public struct Screen: Sendable {
        public let full: CGRect
        public let visible: CGRect
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var previous: [Int: CGRect] = [:]
    private static let memoryLimit = 128

    @discardableResult
    public static func perform(_ action: RightKitWindowAction) -> Bool {
        guard let window = focusedWindow() else { return false }
        return perform(action, on: window)
    }

    @discardableResult
    public static func perform(_ action: RightKitWindowAction, on window: RightKitAXElement) -> Bool {
        guard isMovable(window), let current = window.frame else { return false }
        let all = screens()
        guard let index = screenIndex(for: current, in: all) else { return false }
        let key = window.hashValue
        switch action {
        case .restore:
            guard let saved = remembered(key) else { return false }
            forget(key)
            return setFrame(saved, of: window)
        case .nextDisplay, .previousDisplay:
            guard all.count > 1 else { return false }
            let step = action == .nextDisplay ? 1 : all.count - 1
            let there = all[(index + step) % all.count]
            let target = RightKitWindowGeometry.moved(current, from: all[index].visible, to: there.visible)
            return move(window, from: current, to: target, key: key)
        default:
            guard let target = RightKitWindowGeometry.target(for: action, current: current,
                                                     visible: all[index].visible)
            else { return false }
            return move(window, from: current, to: target, key: key)
        }
    }

    @discardableResult
    public static func toggleMaximize(_ window: RightKitAXElement) -> Bool {
        guard isMovable(window), let current = window.frame else { return false }
        let all = screens()
        guard let index = screenIndex(for: current, in: all) else { return false }
        let visible = all[index].visible.integral
        let key = window.hashValue
        if near(current, visible), let saved = remembered(key) {
            forget(key)
            return setFrame(saved, of: window)
        }
        return move(window, from: current, to: visible, key: key)
    }

    public static func focusedWindow() -> RightKitAXElement? {
        let system = RightKitAXElement.systemWide
        system.setMessagingTimeout(0.15)
        guard let focusedApp = system.element("AXFocusedApplication"), let pid = focusedApp.pid else { return nil }
        let application = RightKitAXElement.application(pid: pid, messagingTimeout: 0.25)
        return application.focusedWindow
    }

    public static func screens() -> [Screen] {
        guard let primary = NSScreen.screens.first else { return [] }
        let height = primary.frame.height
        func flip(_ rect: CGRect) -> CGRect {
            CGRect(x: rect.minX, y: height - rect.maxY, width: rect.width, height: rect.height)
        }
        return NSScreen.screens.map { Screen(full: flip($0.frame), visible: flip($0.visibleFrame)) }
    }

    public static func screenIndex(for window: CGRect, in screens: [Screen]) -> Int? {
        var best: Int?
        var bestArea: CGFloat = 0
        for (index, screen) in screens.enumerated() {
            let overlap = screen.full.intersection(window)
            let area = overlap.isNull ? 0 : overlap.width * overlap.height
            if area > bestArea {
                bestArea = area
                best = index
            }
        }
        return best ?? (screens.isEmpty ? nil : 0)
    }

    private static func move(_ window: RightKitAXElement, from current: CGRect, to target: CGRect,
                             key: Int) -> Bool {
        if !near(current, target) { remember(current, key) }
        return setFrame(target, of: window)
    }

    private static func setFrame(_ rect: CGRect, of window: RightKitAXElement) -> Bool {
        (try? window.setFrame(rect)) != nil
    }

    private static func isMovable(_ window: RightKitAXElement) -> Bool {
        guard (window.pid ?? 0) != ProcessInfo.processInfo.processIdentifier else { return false }
        guard window.isFullScreen != true else { return false }
        return window.isSettable("AXPosition") && window.isSettable("AXSize")
    }

    private static func near(_ a: CGRect, _ b: CGRect) -> Bool {
        abs(a.minX - b.minX) < 3 && abs(a.minY - b.minY) < 3
            && abs(a.width - b.width) < 3 && abs(a.height - b.height) < 3
    }

    private static func remember(_ frame: CGRect, _ key: Int) {
        lock.lock(); defer { lock.unlock() }
        if previous.count >= memoryLimit, previous[key] == nil { previous.removeAll() }
        previous[key] = frame
    }

    private static func remembered(_ key: Int) -> CGRect? {
        lock.lock(); defer { lock.unlock() }
        return previous[key]
    }

    private static func forget(_ key: Int) {
        lock.lock(); defer { lock.unlock() }
        previous[key] = nil
    }
}
#endif
