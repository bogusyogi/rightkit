import Foundation
import XCTest
@testable import RightKitSettingsModel

final class SettingsLauncherConfigTests: XCTestCase {
    /// Every list the launcher stores; an editor that saves one list keeps all the others.
    private let stored = """
    {"pinnedApps":["/A.app"],"fileFolders":["/F"],"appHotkeys":[{"path":"/A.app","hotkey":"ctrl+a"}],\
    "quicklinks":[{"name":"q","keyword":"k","template":"t"}],"snippets":[{"name":"s","keyword":"k","body":"b"}],\
    "commands":[{"name":"c","keyword":"k","command":"ls","hotkey":"ctrl+c"}],"notesEnabled":false,\
    "shortcutAliases":[{"shortcut":"Resize","alias":"rs"}],"shortcutHotkeys":[{"shortcut":"Resize","hotkey":"ctrl+r"}]}
    """

    private func object(_ json: String) throws -> NSDictionary {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? NSDictionary)
    }

    func testSavingKeepsEveryStoredList() throws {
        XCTAssertEqual(try object(SettingsLauncherConfig.parse(stored).trimmingAliases().json()), try object(stored))
    }

    func testEditingOneListKeepsTheShortcutHotkeys() throws {
        var draft = SettingsLauncherConfig.parse(stored)
        draft.pinnedApps.append("/B.app")
        let saved = SettingsLauncherConfig.parse(draft.json())
        XCTAssertEqual(saved.shortcutHotkeys.map(\.shortcut), ["Resize"])
        XCTAssertEqual(saved.shortcutHotkeys.map(\.hotkey), ["ctrl+r"])
    }

    func testShortcutDisplayUsesTheHostsNames() {
        let names = ["ctrl": "Control", "cmd": "Command"]
        XCTAssertEqual(SettingsRules.shortcutDisplay("ctrl+cmd+v", names: names, separator: " "), "Control Command V")
        XCTAssertEqual(SettingsRules.shortcutDisplay("ctrl+space", names: names, separator: "+"), "Control+Space")
    }
}
