#if os(macOS)
import XCTest
@testable import RightKitHotkeys

final class StripShortcutTests: XCTestCase {
    private typealias Shortcut = RightKitStripSettingsPlan.Shortcut

    func testTheShortcutIsWantedOnlyWithBothSwitchesOn() {
        XCTAssertTrue(Shortcut(text: "a", featureOn: true, stripOn: true).isWanted)
        XCTAssertFalse(Shortcut(text: "a", featureOn: false, stripOn: true).isWanted)
        XCTAssertFalse(Shortcut(text: "a", featureOn: true, stripOn: false).isWanted)
    }

    func testOnlyTheTextAndTheSwitchesRebindIt() {
        let on = Shortcut(text: "a", featureOn: true, stripOn: true)
        XCTAssertEqual(on, Shortcut(text: "a", featureOn: true, stripOn: true))
        XCTAssertNotEqual(on, Shortcut(text: "b", featureOn: true, stripOn: true))
        XCTAssertNotEqual(on, Shortcut(text: "a", featureOn: false, stripOn: true))
        XCTAssertNotEqual(on, Shortcut(text: "a", featureOn: true, stripOn: false))
    }
}
#endif
