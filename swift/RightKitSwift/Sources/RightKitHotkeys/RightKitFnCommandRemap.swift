import Foundation

#if os(macOS)
import Carbon.HIToolbox
import CoreGraphics

/// Makes Fn act as Command for the editing letters and as Option for the arrows. Feed it key and
/// flags-changed events from a HID event tap.
public final class RightKitFnCommandRemap: @unchecked Sendable {
    private static let fnKeyCode: Int64 = 63
    private static let letters: Set<Int64> = [8, 9, 7, 0, 6, 1, 3, 17, 13, 15]
    private static let arrows: Set<Int64> = [123, 124, 125, 126]
    private static let commandKey: Int64 = 55
    private static let optionKey: Int64 = 58

    /// What happened to one Fn-V, for the host's own diagnostics.
    public struct PasteNote: Sendable, Equatable {
        public let isNew: Bool
        public let flagged: Bool
        public let shift: Bool
        public let secureInput: Bool
    }

    private let lock = NSLock()
    private var fnDown = false
    private var held: [Int64: CGEventFlags] = [:]
    private let marker: Int64
    private var watcher: Timer?
    private var blockedNoted = false
    private let source = CGEventSource(stateID: .hidSystemState)

    /// Fn is held while a password field or Secure Keyboard Entry keeps the keys from the tap. Called
    /// once per such spell.
    public var onSecureInputBlocked: (() -> Void)?
    public var onPasteKey: (@Sendable (PasteNote) -> Void)?

    /// `marker` goes into the source user data of every posted event, so the host's own taps can tell
    /// them apart.
    public init(marker: Int64) {
        self.marker = marker
    }

    public func reset() {
        stopWatching()
        lock.lock(); fnDown = false; let keys = held; held = [:]; lock.unlock()
        for key in keys.keys { post(key, down: false, flags: []) }
    }

    public func startWatching() {
        guard watcher == nil else { return }
        let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in self?.checkSecureInput() }
        timer.tolerance = 0.1
        RunLoop.main.add(timer, forMode: .common)
        watcher = timer
    }

    public func stopWatching() {
        watcher?.invalidate()
        watcher = nil
        blockedNoted = false
    }

    private func checkSecureInput() {
        guard IsSecureEventInputEnabled() else { blockedNoted = false; return }
        guard !blockedNoted else { return }
        let physicallyDown = CGEventSource.flagsState(.hidSystemState).contains(.maskSecondaryFn)
        lock.lock(); let seen = fnDown; lock.unlock()
        guard physicallyDown, !seen else { return }
        blockedNoted = true
        onSecureInputBlocked?()
    }

    private func post(_ key: Int64, down: Bool, flags: CGEventFlags) {
        guard let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(key), keyDown: down) else { return }
        event.type = .flagsChanged
        event.flags = flags
        event.setIntegerValueField(.eventSourceUserData, value: marker)
        event.post(tap: .cghidEventTap)
    }

    public func handle(_ type: CGEventType, _ event: CGEvent) -> RightKitTapDecision {
        if event.getIntegerValueField(.eventSourceUserData) == marker { return .pass }
        let key = event.getIntegerValueField(.keyboardEventKeycode)
        switch type {
        case .flagsChanged:
            if key == Self.fnKeyCode {
                let down = event.flags.contains(.maskSecondaryFn)
                lock.lock(); fnDown = down; let release = held; held = [:]; lock.unlock()
                for code in release.keys { post(code, down: false, flags: []) }
            }
        case .keyDown, .keyUp:
            let isLetter = Self.letters.contains(key)
            let isArrow = Self.arrows.contains(key)
            let flagged = event.flags.contains(.maskSecondaryFn)
            lock.lock(); let tracked = fnDown; lock.unlock()
            let stillDown = tracked && CGEventSource.keyState(.hidSystemState, key: CGKeyCode(Self.fnKeyCode))
            let fromKeyboard = event.getIntegerValueField(.eventSourceUnixProcessID) == 0
            let hasFn = flagged || (stillDown && fromKeyboard)
            if !flagged, !stillDown, !isArrow {
                lock.lock()
                let stale = fnDown || !held.isEmpty
                let release = held
                fnDown = false; held = [:]
                lock.unlock()
                if stale { for code in release.keys { post(code, down: false, flags: []) } }
            }
            guard isLetter || isArrow, hasFn else { return .pass }
            if isArrow, !tracked { return .pass }
            let modifier: CGEventFlags = isLetter ? .maskCommand : .maskAlternate
            let modifierKey = isLetter ? Self.commandKey : Self.optionKey
            var isNew = false
            if type == .keyDown {
                lock.lock(); isNew = held[modifierKey] == nil; if isNew { held[modifierKey] = modifier }; lock.unlock()
            }
            var flags = event.flags
            flags.remove(.maskSecondaryFn)
            flags.insert(modifier)
            event.flags = flags
            if type == .keyDown, key == 9 {
                onPasteKey?(PasteNote(isNew: isNew, flagged: flagged, shift: flags.contains(.maskShift),
                                      secureInput: IsSecureEventInputEnabled()))
            }
            if isNew, let copy = event.copy() {
                post(modifierKey, down: true, flags: flags.union(.maskSecondaryFn))
                copy.setIntegerValueField(.eventSourceUserData, value: marker)
                copy.post(tap: .cghidEventTap)
                return .swallow
            }
        default:
            break
        }
        return .pass
    }
}
#endif
