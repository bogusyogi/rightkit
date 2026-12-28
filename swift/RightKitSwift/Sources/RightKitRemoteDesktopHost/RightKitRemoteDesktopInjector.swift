#if os(macOS)
import CoreGraphics

/// Posts CGEvents and remembers what is held. Confined to its owner's queue.
final class RightKitRemoteDesktopInjector {
    private let source = CGEventSource(stateID: .hidSystemState)
    private var held = RightKitRemoteDesktopHeld()
    private var pointer = CGPoint.zero

    /// `bounds` is the shared display in global points. Returns whether an event was posted.
    func post(_ input: RightKitRemoteDesktopInput, in bounds: CGRect) -> Bool {
        switch input {
        case let .pointerMove(x, y):
            guard let target = Self.target(x, y, bounds) else { return false }
            pointer = target
            let dragged = held.buttons.min { $0.rawValue < $1.rawValue }
            let type: CGEventType = switch dragged {
            case .left?: .leftMouseDragged
            case .right?: .rightMouseDragged
            case .middle?: .otherMouseDragged
            case nil: .mouseMoved
            }
            return mouse(type, dragged ?? .left, clickCount: nil)
        case let .button(button, down, x, y, clickCount):
            guard let target = Self.target(x, y, bounds), held.button(button, down: down) else { return false }
            pointer = target
            return mouse(Self.type(button, down: down), button, clickCount: min(max(clickCount, 1), 3))
        case let .scroll(deltaX, deltaY):
            guard let event = CGEvent(
                scrollWheelEvent2Source: source, units: .pixel, wheelCount: 2,
                wheel1: min(max(deltaY, -10_000), 10_000), wheel2: min(max(deltaX, -10_000), 10_000), wheel3: 0)
            else { return false }
            send(event)
            return true
        case let .key(code, down):
            guard code <= 0x7F else { return false }
            let repeated = down && held.keys.contains(code)
            guard held.key(code, down: down) else { return false }
            return key(code, down: down, repeated: repeated)
        case .releaseAll:
            releaseAll()
            return true
        }
    }

    func releaseAll() {
        let drained = held.drain()
        var keys = drained.keys
        // Flags must still show the modifiers that are not yet released.
        for button in drained.buttons {
            held = Self.holding(keys)
            _ = mouse(Self.type(button, down: false), button, clickCount: 1)
        }
        while !keys.isEmpty {
            let code = keys.removeFirst()
            held = Self.holding(keys)
            _ = key(code, down: false, repeated: false)
        }
        held = RightKitRemoteDesktopHeld()
    }

    private static func holding(_ keys: [UInt16]) -> RightKitRemoteDesktopHeld {
        var held = RightKitRemoteDesktopHeld()
        for code in keys { _ = held.key(code, down: true) }
        return held
    }

    private static func target(_ x: Double, _ y: Double, _ bounds: CGRect) -> CGPoint? {
        RightKitRemoteDesktopRules.point(
            x: x, y: y, originX: bounds.minX, originY: bounds.minY, width: bounds.width, height: bounds.height
        ).map { CGPoint(x: $0.x, y: $0.y) }
    }

    private static func type(_ button: RightKitRemoteDesktopButton, down: Bool) -> CGEventType {
        switch button {
        case .left: down ? .leftMouseDown : .leftMouseUp
        case .right: down ? .rightMouseDown : .rightMouseUp
        case .middle: down ? .otherMouseDown : .otherMouseUp
        }
    }

    private func mouse(_ type: CGEventType, _ button: RightKitRemoteDesktopButton, clickCount: Int?) -> Bool {
        let cgButton: CGMouseButton = switch button {
        case .left: .left
        case .right: .right
        case .middle: .center
        }
        guard let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: pointer, mouseButton: cgButton)
        else { return false }
        if let clickCount { event.setIntegerValueField(.mouseEventClickState, value: Int64(clickCount)) }
        send(event)
        return true
    }

    private func key(_ code: UInt16, down: Bool, repeated: Bool) -> Bool {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down) else { return false }
        if repeated { event.setIntegerValueField(.keyboardEventAutorepeat, value: 1) }
        send(event)
        return true
    }

    /// Modifier flags come from what the remote side holds; other flags the event was made with stay.
    private func send(_ event: CGEvent) {
        var flags = event.flags.subtracting([.maskShift, .maskControl, .maskAlternate, .maskCommand])
        for code in held.keys {
            switch code {
            case 54, 55: flags.insert(.maskCommand)
            case 56, 60: flags.insert(.maskShift)
            case 58, 61: flags.insert(.maskAlternate)
            case 59, 62: flags.insert(.maskControl)
            default: break
            }
        }
        event.flags = flags
        event.post(tap: .cghidEventTap)
    }
}
#endif
