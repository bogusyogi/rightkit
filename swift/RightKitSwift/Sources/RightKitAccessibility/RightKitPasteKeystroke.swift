#if os(macOS)
import AppKit
import ApplicationServices
import Carbon.HIToolbox

@MainActor
public enum RightKitPasteKeystroke {
    public static var canSendKeys: Bool { RightKitAXTrust.isTrusted() }

    private static var asked = false

    public static func askForAccessibilityOnce() {
        guard !asked, !RightKitAXTrust.isTrusted() else { return }
        asked = true
        _ = RightKitAXTrust.isTrusted(prompt: true)
    }

    /// Runs `send` when this process may press keys. Otherwise asks for Accessibility once and runs
    /// `leftOnClipboard`, so the host can say the text is there to paste by hand.
    public static func sendOrAsk(_ send: () -> Void, leftOnClipboard: () -> Void) {
        guard canSendKeys else {
            askForAccessibilityOnce()
            leftOnClipboard()
            return
        }
        send()
    }

    private static let activationSeconds: Double = 1.5

    @MainActor private final class ActivationWait {
        var observer: NSObjectProtocol?
        var deadline: DispatchWorkItem?
        var settled = false
    }

    public static func paste(into app: NSRunningApplication?,
                             onTargetNotFront: @escaping @MainActor () -> Void,
                             onSecureInput: @escaping @MainActor () -> Void,
                             afterKeystroke: (@MainActor () -> Void)? = nil) {
        func isFront(_ target: NSRunningApplication) -> Bool {
            NSWorkspace.shared.frontmostApplication?.processIdentifier == target.processIdentifier
        }
        func send() {
            sendCommandV(onSecureInput: onSecureInput)
            afterKeystroke?()
        }
        guard let app, !isFront(app) else {
            send()
            return
        }
        let wait = ActivationWait()
        let center = NSWorkspace.shared.notificationCenter
        func settle(front: Bool) {
            guard !wait.settled else { return }
            wait.settled = true
            if let observer = wait.observer { center.removeObserver(observer) }
            wait.deadline?.cancel()
            if front {
                send()
            } else {
                onTargetNotFront()
            }
        }
        wait.observer = center.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
                                           object: nil, queue: .main) { note in
            guard let activated = note.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication,
                  activated.processIdentifier == app.processIdentifier else { return }
            MainActor.assumeIsolated { settle(front: true) }
        }
        let deadline = DispatchWorkItem {
            MainActor.assumeIsolated { settle(front: isFront(app)) }
        }
        wait.deadline = deadline
        DispatchQueue.main.asyncAfter(deadline: .now() + activationSeconds, execute: deadline)
        app.activate()
    }

    private static let heldKeys: [(key: Int, flag: CGEventFlags)] = [
        (kVK_Shift, .maskShift), (kVK_RightShift, .maskShift),
        (kVK_Option, .maskAlternate), (kVK_RightOption, .maskAlternate),
        (kVK_Control, .maskControl), (kVK_RightControl, .maskControl),
    ]

    private static func sendCommandV(onSecureInput: @MainActor () -> Void) {
        if IsSecureEventInputEnabled() {
            onSecureInput()
            return
        }
        let source = CGEventSource(stateID: .combinedSessionState)
        let held = heldKeys.filter {
            CGEventSource.keyState(.hidSystemState, key: CGKeyCode($0.key))
        }
        func post(_ key: Int, down: Bool, flags: CGEventFlags) {
            let event = CGEvent(keyboardEventSource: source, virtualKey: CGKeyCode(key), keyDown: down)
            event?.flags = flags
            event?.post(tap: .cghidEventTap)
        }
        var remaining: CGEventFlags = []
        for entry in held { remaining.formUnion(entry.flag) }
        for entry in held {
            remaining.remove(entry.flag)
            post(entry.key, down: false, flags: remaining)
        }
        post(kVK_ANSI_V, down: true, flags: .maskCommand)
        post(kVK_ANSI_V, down: false, flags: .maskCommand)
        var pressed: CGEventFlags = []
        for entry in held where CGEventSource.keyState(.hidSystemState, key: CGKeyCode(entry.key)) {
            pressed.formUnion(entry.flag)
            post(entry.key, down: true, flags: pressed)
        }
    }
}
#endif
