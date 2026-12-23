#if os(macOS)
import AppKit
import ApplicationServices
import RightKitAccessibility
import RightKitHotkeys

public final class RightKitDockClickMinimize {
    private static let systemWide: RightKitAXElement = {
        let element = RightKitAXElement.systemWide
        element.setMessagingTimeout(0.15)
        return element
    }()

    private let lock = NSLock()
    private let queue: DispatchQueue
    private var press = 0
    private var onFrontIcon: (id: Int, pid: pid_t, location: CGPoint)?

    public init(queueLabel: String) {
        queue = DispatchQueue(label: queueLabel, qos: .userInitiated)
    }

    public func handle(_ type: CGEventType, _ event: CGEvent) -> RightKitTapDecision {
        switch type {
        case .leftMouseDown:
            lock.lock(); press += 1; let id = press; onFrontIcon = nil; lock.unlock()
            let blockers: CGEventFlags = [.maskCommand, .maskAlternate, .maskControl, .maskShift]
            guard event.flags.intersection(blockers).isEmpty else { return .pass }
            let location = event.location
            queue.async { [weak self] in self?.check(id, at: location) }
        case .leftMouseUp:
            lock.lock(); let id = press; lock.unlock()
            let here = event.location
            queue.async { [weak self] in self?.release(id, at: here) }
        default:
            break
        }
        return .pass
    }

    public func reset() {
        lock.lock(); press += 1; onFrontIcon = nil; lock.unlock()
    }

    private func check(_ id: Int, at location: CGPoint) {
        lock.lock(); let current = press == id; lock.unlock()
        guard current,
              let front = NSWorkspace.shared.frontmostApplication,
              front.processIdentifier != ProcessInfo.processInfo.processIdentifier,
              let appURL = front.bundleURL,
              let hit = Self.systemWide.element(atPosition: location),
              hit.string("AXRole") == "AXDockItem",
              let itemURL = (try? hit.value("AXURL")) as? URL,
              itemURL.standardizedFileURL == appURL.standardizedFileURL,
              !Self.visibleWindows(of: front.processIdentifier).isEmpty
        else { return }
        lock.lock()
        if press == id { onFrontIcon = (id, front.processIdentifier, location) }
        lock.unlock()
    }

    private func release(_ id: Int, at here: CGPoint) {
        lock.lock()
        let click = onFrontIcon?.id == id ? onFrontIcon : nil
        if click != nil { onFrontIcon = nil }
        lock.unlock()
        guard let click else { return }
        guard hypot(here.x - click.location.x, here.y - click.location.y) < 6 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            for window in Self.visibleWindows(of: click.pid) {
                try? RightKitAXWindowAction.setMinimized(window, true)
            }
        }
    }

    private static func visibleWindows(of pid: pid_t) -> [RightKitAXElement] {
        let application = RightKitAXElement.application(pid: pid, messagingTimeout: 0.25)
        return application.windows.filter {
            $0.subrole == "AXStandardWindow" && $0.isMinimized == false
        }
    }
}
#endif
