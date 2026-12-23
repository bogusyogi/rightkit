#if os(macOS)
import XCTest
@testable import RightKitHotkeys

final class MiddleClickTriggerTests: XCTestCase {
    func testReleaseBeforeTheLinkCheckIsSwallowed() {
        let press = RightKitMiddlePressState()
        let id = press.begin()
        XCTAssertTrue(press.release())
        XCTAssertTrue(press.decide(id: id, onLink: false) { _ in XCTFail() })
    }

    func testALinkPressIsSentOnAndItsReleasePasses() {
        let press = RightKitMiddlePressState()
        let id = press.begin()
        var sent: [Bool] = []
        XCTAssertFalse(press.decide(id: id, onLink: true) { sent.append($0) })
        XCTAssertEqual(sent, [true])
        XCTAssertFalse(press.release())
    }
}
#endif
