#if os(macOS)
import Foundation
import RightKitHotkeys

/// The line a configured launcher shortcut gets when it is not live.
public struct RightKitLauncherHotkeyWords {
    public var unreadable: (_ text: String) -> String
    public var taken: (_ text: String, _ name: String) -> String
    public var shortcutTaken: (_ text: String, _ name: String) -> String

    public init(unreadable: @escaping (String) -> String, taken: @escaping (String, String) -> String,
                shortcutTaken: @escaping (String, String) -> String) {
        self.unreadable = unreadable
        self.taken = taken
        self.shortcutTaken = shortcutTaken
    }
}

/// The ids configured shortcuts are bound under: each kind counts up from its own.
public struct RightKitLauncherHotkeyIDs: Sendable {
    public let app: UInt32
    public let command: UInt32
    public let shortcut: UInt32

    public init(app: UInt32, command: UInt32, shortcut: UInt32) {
        self.app = app
        self.command = command
        self.shortcut = shortcut
    }
}

extension RightKitLauncherConfig {
    /// Binds every configured shortcut and returns a line for each that is not live. An app's shortcut
    /// toggles the app; shortcuts of the Shortcuts app are bound only when `shortcutsOn`. `alsoBind`
    /// runs between the commands and those.
    @MainActor
    public func bindHotkeys(
        on hotkeys: RightKitKeyedHotkeys, ids: RightKitLauncherHotkeyIDs, shortcutsOn: Bool,
        parse: (String) -> RightKitHotkeyCombo?, words: RightKitLauncherHotkeyWords,
        runCommand: @escaping @MainActor (RightKitLauncherCommand) -> Void, alsoBind: () -> String? = { nil }
    ) -> [String] {
        var problems = hotkeys.bind(
            appHotkeys.map { binding -> RightKitTypedHotkey? in
                let url = URL(fileURLWithPath: binding.path)
                return RightKitTypedHotkey(text: binding.hotkey, name: url.deletingPathExtension().lastPathComponent) {
                    RightKitRunningApps.toggle(url)
                }
            },
            from: ids.app, parse: parse, unreadable: words.unreadable, taken: words.taken)
        problems += hotkeys.bind(
            commands.map { command -> RightKitTypedHotkey? in
                guard !command.hotkey.isEmpty else { return nil }
                return RightKitTypedHotkey(text: command.hotkey, name: command.name) { runCommand(command) }
            },
            from: ids.command, parse: parse, unreadable: words.unreadable, taken: words.taken)
        if let problem = alsoBind() { problems.append(problem) }
        guard shortcutsOn else { return problems }
        problems += hotkeys.bind(
            shortcutHotkeys.map { binding -> RightKitTypedHotkey? in
                let name = binding.shortcut.trimmingCharacters(in: .whitespaces)
                return RightKitTypedHotkey(text: binding.hotkey, name: name, isUsable: !name.isEmpty) {
                    RightKitShortcuts.run(name)
                }
            },
            from: ids.shortcut, parse: parse, unreadable: words.unreadable, taken: words.shortcutTaken)
        return problems
    }
}
#endif
