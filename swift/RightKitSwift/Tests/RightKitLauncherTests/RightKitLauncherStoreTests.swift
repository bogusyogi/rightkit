import XCTest
@testable import RightKitLauncher

final class RightKitLauncherStoreTests: XCTestCase {
    func testConfigRoundTripsAndDropsUnusableAliases() {
        let json = #"{"shortcutAliases":[{"shortcut":"A","alias":"ok"},{"shortcut":"B","alias":"OK"},{"shortcut":"C","alias":"no!"}]}"#
        let config = RightKitLauncherConfig.decode(json)
        XCTAssertEqual(config.shortcutAliases, [RightKitLauncherShortcutAlias(shortcut: "A", alias: "ok")])
        XCTAssertTrue(config.notesEnabled)
        XCTAssertEqual(RightKitLauncherConfig.decode(config.encoded()), config)
    }

    func testSnippetNestingStopsAtItself() {
        let snippets = [RightKitLauncherSnippet(name: "a", keyword: "", body: "x {snippet:a}")]
        XCTAssertEqual(RightKitSnippetNesting.expand("{snippet:a}", snippets: snippets), "x {snippet:a}")
    }

    func testSnippetNestingKnowsASnippetByBothItsWords() {
        let snippets = [RightKitLauncherSnippet(name: "a", keyword: "", body: "x {snippet:b}"),
                        RightKitLauncherSnippet(name: "b", keyword: "bk", body: "y {snippet:bk}")]
        XCTAssertEqual(RightKitSnippetNesting.expand("{snippet:a}", snippets: snippets), "x y {snippet:bk}")
    }
}
