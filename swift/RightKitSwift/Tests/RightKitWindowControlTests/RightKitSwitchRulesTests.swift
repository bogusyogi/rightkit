#if os(macOS)
import XCTest
@testable import RightKitWindowControl

final class RightKitSwitchRulesTests: XCTestCase {
    func testTypingAPhonesMessagesNeedsBothSwitches() {
        XCTAssertTrue(RightKitTypingRelay.isAllowed(phoneChats: true, typeIntoChat: true))
        XCTAssertFalse(RightKitTypingRelay.isAllowed(phoneChats: false, typeIntoChat: true))
        XCTAssertFalse(RightKitTypingRelay.isAllowed(phoneChats: true, typeIntoChat: false))
    }

    func testTheConveniencesAreAtWorkWhileEitherPartRuns() {
        XCTAssertTrue(RightKitConveniencesReport.isActive(tapsRunning: true, autoQuitRunning: false))
        XCTAssertTrue(RightKitConveniencesReport.isActive(tapsRunning: false, autoQuitRunning: true))
        XCTAssertFalse(RightKitConveniencesReport.isActive(tapsRunning: false, autoQuitRunning: false))
    }
}
#endif
