#if os(macOS)
import RightKitHotkeys
import XCTest
@testable import RightKitWindowControl

final class RightKitWindowHotkeysTests: XCTestCase {
    @MainActor
    func testAStoredKeyOverridesTheDefaultAndEmptyIsOff() {
        let keys = RightKitWindowHotkeys(options: []) { _ in "ctrl+opt+c" }
        let bindings = [RightKitWindowAction.center.id: ""]
        XCTAssertEqual(keys.shortcut(for: .center, bindings: bindings), "")
        XCTAssertEqual(keys.shortcut(for: .larger, bindings: bindings), "ctrl+opt+c")

        let rows = keys.published(bindings: bindings, title: { $0.id }, groupTitle: { $0.rawValue },
                                  problem: { _ in "no" })
        XCTAssertEqual(rows.count, RightKitWindowAction.allCases.count)
        let center = rows.first { $0["id"] as? String == "center" }
        XCTAssertEqual(center?["shortcut"] as? String, "")
        XCTAssertEqual(center?["default"] as? String, "ctrl+opt+c")
        XCTAssertEqual(center?["error"] as? String, "")
    }

    @MainActor
    func testApplyKeepsFailuresOnlyWhileTheFeatureIsOn() {
        let keys = RightKitWindowHotkeys(options: []) { _ in "" }
        let bindings = [RightKitWindowAction.center.id: "not a key"]
        let unreadable: RightKitWindowHotkeys.Failure = .unreadable(text: "not a key")

        keys.apply(enabled: true, bindings: bindings)
        XCTAssertEqual(keys.failures, [.center: unreadable])
        keys.apply(enabled: false, bindings: bindings)
        XCTAssertEqual(keys.failures, [:])
        keys.apply(enabled: true, bindings: bindings)
        keys.stop()
        XCTAssertEqual(keys.failures, [:])
    }
}
#endif
