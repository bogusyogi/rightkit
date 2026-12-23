#if os(macOS)
import ApplicationServices
import RightKitAccessibility

/// A middle button press that opens something of the host's, except on a link, where the press is
/// sent on so the link still opens in a new tab. Register `handler` on an event tap that sees
/// `otherMouseDown` and `otherMouseUp`.
public enum RightKitMiddleClickTrigger {
    /// `marker` tags the events this sends on, so the tap lets them through.
    public static func handler(
        marker: Int64,
        queueLabel: String,
        open: @escaping @MainActor @Sendable (CGPoint) -> Void
    ) -> RightKitTapHandler {
        let press = RightKitMiddlePressState()
        let queue = DispatchQueue(label: queueLabel, qos: .userInteractive)
        return { type, event in
            let button = event.getIntegerValueField(.mouseEventButtonNumber)
            guard button == 2 else { return .pass }
            if event.getIntegerValueField(.eventSourceUserData) == marker { return .pass }
            if type == .otherMouseUp { return press.release() ? .swallow : .pass }
            guard type == .otherMouseDown else { return .pass }
            let id = press.begin()
            let point = event.location
            queue.async {
                let onLink = isOnLink(at: point)
                let opens = press.decide(id: id, onLink: onLink) { down in
                    send(at: point, down: down, marker: marker)
                }
                if opens {
                    DispatchQueue.main.async {
                        MainActor.assumeIsolated { open(point) }
                    }
                }
            }
            return .swallow
        }
    }

    private static func send(at point: CGPoint, down: Bool, marker: Int64) {
        guard let event = CGEvent(
            mouseEventSource: nil, mouseType: down ? .otherMouseDown : .otherMouseUp,
            mouseCursorPosition: point, mouseButton: .center) else { return }
        event.setIntegerValueField(.eventSourceUserData, value: marker)
        event.setIntegerValueField(.mouseEventClickState, value: 1)
        event.post(tap: .cgSessionEventTap)
    }

    private static func isOnLink(at location: CGPoint) -> Bool {
        let systemWide = RightKitAXElement.systemWide
        systemWide.setMessagingTimeout(0.15)
        guard var element = systemWide.element(atPosition: location) else { return false }
        for _ in 0...3 {
            let role = element.string("AXRole")
            if role == "AXLink" { return true }
            if role == "AXWebArea" || role == "AXScrollArea" || role == "AXWindow" { return false }
            guard let parent = element.element("AXParent") else { return false }
            element = parent
        }
        return false
    }
}

/// Presses whose link check is still running, matched to their releases in order.
final class RightKitMiddlePressState: @unchecked Sendable {
    private enum Answer { case undecided, link, open }
    private struct Press {
        let id: Int
        var released = false
        var answer = Answer.undecided
    }
    private let lock = NSLock()
    private var presses: [Press] = []
    private var nextID = 0

    func begin() -> Int {
        lock.lock(); defer { lock.unlock() }
        nextID += 1
        presses.append(Press(id: nextID))
        return nextID
    }

    /// True when the release belongs to the host and must be swallowed.
    func release() -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let index = presses.firstIndex(where: { !$0.released }) else { return false }
        presses[index].released = true
        switch presses[index].answer {
        case .undecided: return true
        case .link:
            presses.remove(at: index)
            return false
        case .open:
            presses.remove(at: index)
            return true
        }
    }

    /// True when the host should open. On a link the swallowed press, and its release if that has
    /// already happened, are sent on through `send`.
    func decide(id: Int, onLink: Bool, send: (_ down: Bool) -> Void) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let index = presses.firstIndex(where: { $0.id == id }) else { return false }
        if onLink {
            send(true)
            if presses[index].released {
                send(false)
                presses.remove(at: index)
            } else {
                presses[index].answer = .link
            }
            return false
        }
        if presses[index].released {
            presses.remove(at: index)
        } else {
            presses[index].answer = .open
        }
        return true
    }
}
#endif
