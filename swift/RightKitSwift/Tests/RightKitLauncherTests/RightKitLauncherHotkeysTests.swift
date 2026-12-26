#if os(macOS)
import XCTest
import RightKitHotkeys
@testable import RightKitLauncher

final class RightKitLauncherHotkeysTests: XCTestCase {
    @MainActor
    func testEveryUnreadableShortcutIsNamedInOrder() {
        var config = RightKitLauncherConfig()
        config.appHotkeys = [RightKitLauncherAppHotkey(path: "/Applications/A.app", hotkey: "one")]
        config.commands = [RightKitLauncherCommand(name: "c", keyword: "", command: "", hotkey: ""),
                           RightKitLauncherCommand(name: "d", keyword: "", command: "", hotkey: "two")]
        config.shortcutHotkeys = [RightKitLauncherShortcutHotkey(shortcut: "s", hotkey: "three")]
        let words = RightKitLauncherHotkeyWords(unreadable: { "bad \($0)" }, taken: { "\($0) \($1)" },
                                                shortcutTaken: { "\($0) \($1)" })
        let ids = RightKitLauncherHotkeyIDs(app: 100, command: 200, shortcut: 300)
        let keys = RightKitKeyedHotkeys(willPerform: {})
        func problems(shortcutsOn: Bool) -> [String] {
            config.bindHotkeys(on: keys, ids: ids, shortcutsOn: shortcutsOn, parse: { _ in nil }, words: words,
                               runCommand: { _ in }, alsoBind: { "also" })
        }
        XCTAssertEqual(problems(shortcutsOn: true), ["bad one", "bad two", "also", "bad three"])
        XCTAssertEqual(problems(shortcutsOn: false), ["bad one", "bad two", "also"])
    }
}
#endif
