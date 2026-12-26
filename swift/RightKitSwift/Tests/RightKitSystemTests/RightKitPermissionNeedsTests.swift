import XCTest

@testable import RightKitSystem

final class RightKitPermissionNeedsTests: XCTestCase {
    private func features(
        sharing: Bool = false, sendShown: Bool = false, answer: String = "", toolsShown: Bool = false,
        screenshotTools: Bool = false, observe: Bool = false, act: Bool = false
    ) -> RightKitPermissionNeeds.Features {
        RightKitPermissionNeeds.Features(
            sharing: sharing, sendShown: sendShown, windowShortcuts: false, fnCommand: false,
            finderCutPaste: false, dockClickMinimize: false, autoQuit: false, toolWheel: false,
            launcher: true, launcherConflictAnswer: answer, takeOverAnswer: "ours", snippetExpansion: false,
            toolsShown: toolsShown, screenshotTools: screenshotTools, remoteScreenObserve: observe,
            remoteScreenAct: act)
    }

    func testPastingWhatIsSentNeedsSharingAndItsCard() {
        XCTAssertTrue(features(sharing: true, sendShown: true).sendPaste)
        XCTAssertFalse(features(sharing: true).sendPaste)
        XCTAssertFalse(features(sendShown: true).sendPaste)
    }

    func testScreenshotToolsNeedTheirCard() {
        XCTAssertTrue(features(toolsShown: true, screenshotTools: true).screenshotTools)
        XCTAssertFalse(features(toolsShown: true).screenshotTools)
        XCTAssertFalse(features(screenshotTools: true).screenshotTools)
    }

    func testOnlyTheTakeOverAnswerHoldsTheShortcut() {
        XCTAssertTrue(features(answer: "ours").launcherHoldsShortcut)
        XCTAssertFalse(features(answer: "theirs").launcherHoldsShortcut)
        XCTAssertFalse(features().launcherHoldsShortcut)
    }

    func testObservingOrActingIsARemoteScreen() {
        XCTAssertTrue(features(observe: true).remoteScreen)
        XCTAssertTrue(features(act: true).remoteScreen)
        XCTAssertFalse(features().remoteScreen)
    }
}
