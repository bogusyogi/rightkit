#if os(macOS)
import AppKit
import Carbon.HIToolbox
import RightKitOverlay

/// The launcher list a key press acts on.
@MainActor
public protocol RightKitLauncherKeyTarget: AnyObject {
    var isEditingNote: Bool { get }
    var isConfirmingClear: Bool { get }
    var showsChat: Bool { get }
    var showsOutput: Bool { get }
    func closeEditor()
    func deleteNote()
    func cancelClearConfirmation()
    func closeChat()
    func clearOutput()
    func tab(reverse: Bool) -> Bool
    func scrollAnswerToEnd()
    func move(_ delta: Int)
    func activate(_ position: Int?)
    /// Shift Return.
    func activatePlain()
    /// Command Return.
    func openDetailOnSelected()
    func togglePinSelected()
    func quitSelected()
}

@MainActor
public enum RightKitLauncherKeys {
    /// True when the press was used. `fieldHasFocus` false sends typed text to `buffer`.
    public static func handle(_ event: NSEvent, target: RightKitLauncherKeyTarget, fieldHasFocus: Bool,
                              buffer: (String) -> Void, dismiss: () -> Void) -> Bool {
        let code = Int(event.keyCode)
        let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if target.isEditingNote {
            if code == kVK_Escape {
                target.closeEditor()
                return true
            }
            if code == kVK_Delete, modifiers == .command {
                target.deleteNote()
                return true
            }
            return false
        }
        if code == kVK_Delete, modifiers == .command {
            target.deleteNote()
            return true
        }
        switch code {
        case kVK_Escape:
            if target.isConfirmingClear {
                target.cancelClearConfirmation()
            } else if target.showsChat {
                target.closeChat()
            } else if target.showsOutput {
                target.clearOutput()
            } else {
                dismiss()
            }
            return true
        case kVK_Tab:
            return target.tab(reverse: event.modifierFlags.contains(.shift))
        case kVK_End where target.showsChat:
            target.scrollAnswerToEnd()
            return true
        case kVK_DownArrow:
            target.move(1)
            return true
        case kVK_UpArrow:
            target.move(-1)
            return true
        case kVK_Return, kVK_ANSI_KeypadEnter:
            if modifiers == .shift {
                target.activatePlain()
            } else if modifiers == .command {
                target.openDetailOnSelected()
            } else {
                target.activate(nil)
            }
            return true
        default:
            break
        }
        if !fieldHasFocus, !target.showsOutput, !target.showsChat, let text = RightKitTypedText.of(event) {
            buffer(text)
            return true
        }
        guard modifiers == .command, let key = event.charactersIgnoringModifiers?.lowercased() else { return false }
        if let digit = Int(key), (1...9).contains(digit) {
            target.activate(digit - 1)
            return true
        }
        switch key {
        case "p":
            target.togglePinSelected()
            return true
        case "q":
            target.quitSelected()
            return true
        default:
            return false
        }
    }
}
#endif
