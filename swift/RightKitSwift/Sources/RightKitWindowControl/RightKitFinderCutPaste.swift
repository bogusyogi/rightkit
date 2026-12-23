#if os(macOS)
import AppKit
import RightKitAccessibility
import RightKitHotkeys

public final class RightKitFinderCutPaste {
    private static let finderID = "com.apple.finder"
    private static let keyC: Int64 = 8
    private static let keyX: Int64 = 7
    private static let keyV: Int64 = 9
    private static let marker: Int64 = 0x4366_7470
    private static let pollInterval: TimeInterval = 0.02
    private static let copyWait: TimeInterval = 10

    private struct Cut {
        let before: Int
        let frontmostUntil = Date().addingTimeInterval(RightKitFinderCutPaste.copyWait)
        var changeCount: Int?
    }

    private let lock = NSLock()
    private var cut: Cut?
    private var swallowedKeys: Set<Int64> = []
    private let source = CGEventSource(stateID: .hidSystemState)

    public init() {}

    public func reset() {
        lock.lock(); cut = nil; swallowedKeys = []; lock.unlock()
    }

    public func markCut() {
        let now = NSPasteboard.general.changeCount
        lock.lock(); cut = Cut(before: now, changeCount: now); lock.unlock()
    }

    public func handle(_ type: CGEventType, _ event: CGEvent) -> RightKitTapDecision {
        guard type == .keyDown || type == .keyUp else { return .pass }
        if event.getIntegerValueField(.eventSourceUserData) == Self.marker { return .pass }
        let key = event.getIntegerValueField(.keyboardEventKeycode)
        if type == .keyUp {
            lock.lock(); let swallow = swallowedKeys.remove(key) != nil; lock.unlock()
            return swallow ? .swallow : .pass
        }
        let modifiers: CGEventFlags = [.maskCommand, .maskShift, .maskAlternate, .maskControl]
        guard event.flags.intersection(modifiers) == .maskCommand,
              key == Self.keyC || key == Self.keyX || key == Self.keyV,
              let finder = NSWorkspace.shared.frontmostApplication,
              finder.bundleIdentifier == Self.finderID,
              Self.textInputIsNotFocused(pid: finder.processIdentifier)
        else { return .pass }

        switch key {
        case Self.keyC:
            reset()
            return .pass
        case Self.keyX:
            let before = NSPasteboard.general.changeCount
            lock.lock(); cut = Cut(before: before, changeCount: nil); swallowedKeys.insert(key); lock.unlock()
            Self.post(Self.keyC, flags: .maskCommand)
            DispatchQueue.global().async { [weak self] in self?.settle(wait: Self.copyWait) }
            return .swallow
        default:
            lock.lock()
            let pending = cut
            lock.unlock()
            guard let pending else { return .pass }
            if pending.changeCount != nil {
                guard settle(wait: 0) else { return .pass }
                lock.lock(); cut = nil; swallowedKeys.insert(key); lock.unlock()
                Self.post(Self.keyV, flags: [.maskCommand, .maskAlternate])
                return .swallow
            }
            lock.lock(); swallowedKeys.insert(key); lock.unlock()
            DispatchQueue.global().async { [weak self] in
                guard let self else { return }
                if self.settle(wait: Self.copyWait) {
                    self.lock.lock(); self.cut = nil; self.lock.unlock()
                    Self.post(Self.keyV, flags: [.maskCommand, .maskAlternate])
                } else {
                    Self.post(Self.keyV, flags: .maskCommand)
                }
            }
            return .swallow
        }
    }

    @discardableResult
    private func settle(wait: TimeInterval = 0) -> Bool {
        let deadline = Date().addingTimeInterval(wait)
        while true {
            lock.lock()
            guard var pending = cut else { lock.unlock(); return false }
            let now = NSPasteboard.general.changeCount
            if pending.changeCount == nil, now != pending.before {
                if Self.finderFileCopy(frontmostCounts: Date() < pending.frontmostUntil) {
                    pending.changeCount = now
                    cut = pending
                } else {
                    cut = nil
                    lock.unlock()
                    return false
                }
            }
            let intact = pending.changeCount == now && Self.holdsFileURLs()
            let landed = pending.changeCount != nil
            if landed && !intact { cut = nil }
            lock.unlock()
            if landed { return intact }
            if Date() >= deadline { return false }
            Thread.sleep(forTimeInterval: Self.pollInterval)
        }
    }

    private static func finderFileCopy(frontmostCounts: Bool) -> Bool {
        guard holdsFileURLs() else { return false }
        let types = NSPasteboard.general.types ?? []
        if types.contains(NSPasteboard.PasteboardType("com.apple.finder.node")) { return true }
        return frontmostCounts && NSWorkspace.shared.frontmostApplication?.bundleIdentifier == finderID
    }

    private static func holdsFileURLs() -> Bool {
        NSPasteboard.general.canReadObject(forClasses: [NSURL.self],
                                           options: [.urlReadingFileURLsOnly: true])
    }

    private static func post(_ key: Int64, flags: CGEventFlags) {
        for down in [true, false] {
            guard let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(key), keyDown: down) else { continue }
            event.flags = flags
            event.setIntegerValueField(.eventSourceUserData, value: marker)
            event.post(tap: .cghidEventTap)
        }
    }

    private static func textInputIsNotFocused(pid: pid_t) -> Bool {
        guard RightKitAXTrust.isTrusted(prompt: false) else { return false }
        let app = RightKitAXElement.application(pid: pid, messagingTimeout: 0.1)
        guard let focused = app.element("AXFocusedUIElement") else { return false }
        let role = focused.string("AXRole") ?? ""
        let subrole = focused.string("AXSubrole") ?? ""
        return !["AXTextField", "AXTextArea", "AXComboBox"].contains(role) && subrole != "AXSearchField"
    }
}
#endif
