import Foundation

#if os(macOS)
import Carbon.HIToolbox

/// Where one shortcut of a host stands after it was bound again.
public enum RightKitShortcutBinding: Equatable, Sendable {
    case off
    /// The text is not a shortcut.
    case unreadable
    /// macOS or another program already has it.
    case inUse
    case failed(OSStatus)
    case bound
}

extension RightKitKeyedHotkeys {
    /// Releases `id` and, when `wanted`, binds `combo` to it; a nil combo is text that did not parse.
    public func rebind(
        id: UInt32, combo: RightKitHotkeyCombo?, wanted: Bool, _ action: @escaping @MainActor () -> Void
    ) -> RightKitShortcutBinding {
        unbind(id)
        guard wanted else { return .off }
        guard let combo else { return .unreadable }
        let status = bind(id: id, keyCode: combo.keyCode, modifiers: combo.modifiers, action)
        if status == OSStatus(eventHotKeyExistsErr) { return .inUse }
        return status == noErr ? .bound : .failed(status)
    }
}

/// What a change of the settings behind a summoned strip asks for.
public struct RightKitStripSettingsPlan: Equatable, Sendable {
    public enum Strip: Equatable, Sendable { case leave, close, rebuild }
    public let rebindsShortcut: Bool
    public let strip: Strip

    /// Nil when nothing changed. A nil `previous` is the first time settings are taken in.
    /// `sameShortcut` says whether the two would bind the same key in the same circumstances.
    public static func plan<Settings: Equatable>(
        previous: Settings?, next: Settings, sameShortcut: (Settings, Settings) -> Bool,
        isOpen: Bool, isEnabled: Bool
    ) -> RightKitStripSettingsPlan? {
        if let previous, previous == next { return nil }
        let rebinds = previous.map { !sameShortcut($0, next) } ?? true
        let strip: Strip = isOpen ? (isEnabled ? .rebuild : .close) : .leave
        return RightKitStripSettingsPlan(rebindsShortcut: rebinds, strip: strip)
    }
}
#endif
