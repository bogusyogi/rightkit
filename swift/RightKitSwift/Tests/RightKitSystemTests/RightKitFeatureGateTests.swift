import XCTest
@testable import RightKitSystem

@MainActor
final class RightKitFeatureGateTests: XCTestCase {
    func testSnippetKeywordsNeedTheLauncherAndTheirOwnSwitch() {
        XCTAssertTrue(RightKitPermissionNeeds.expandsSnippets(launcher: true, snippetExpansion: true))
        XCTAssertFalse(RightKitPermissionNeeds.expandsSnippets(launcher: false, snippetExpansion: true))
        XCTAssertFalse(RightKitPermissionNeeds.expandsSnippets(launcher: true, snippetExpansion: false))
    }

    func testACustomScaleReplacesThePresetOnlyWhileSwitchedOn() {
        XCTAssertEqual(RightKitSizeChoice.scale(preset: 1.25, custom: 0.6, usesCustom: true), 0.6)
        XCTAssertEqual(RightKitSizeChoice.scale(preset: 1.25, custom: 0.6, usesCustom: false), 1.25)
    }

    func testARunningThingIsCountedFromItsStartToItsEnd() {
        let hold = RightKitHold()
        var end: (@MainActor @Sendable () -> Void)?
        hold.counting("shots") { done in
            XCTAssertEqual(hold["shots"], 0)
            end = done
        }
        hold.counting("shots") { _ in }
        XCTAssertEqual(hold["shots"], 2)
        XCTAssertTrue(hold.isHeld)
        end?()
        XCTAssertEqual(hold["shots"], 1)
    }

    func testAStartThatThrowsHoldsNothing() {
        struct Refused: Error {}
        let hold = RightKitHold()
        XCTAssertThrowsError(try hold.counting("shots") { _ in throw Refused() })
        XCTAssertEqual(hold["shots"], 0)
        XCTAssertFalse(hold.isHeld)
    }
}
