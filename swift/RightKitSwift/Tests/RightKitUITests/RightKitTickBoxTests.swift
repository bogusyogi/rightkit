import XCTest
@testable import RightKitUI

final class RightKitTickBoxTests: XCTestCase {
    func testATickedBoxSwapsOnlyAButtonThatHasAnotherChoice() {
        var box = RightKitTickBox()
        XCTAssertEqual(box.choice("once", whenTicked: "always"), "once")
        box.isTicked = true
        XCTAssertEqual(box.choice("once", whenTicked: "always"), "always")
        XCTAssertEqual(box.choice("later", whenTicked: nil), "later")
    }

    func testOnlyOtherWordsStartTheBoxOver() {
        var box = RightKitTickBox(isTicked: true)
        box.follow(["a", "b"], to: ["a", "b"], startsTicked: false)
        XCTAssertTrue(box.isTicked)
        box.follow(["a", "b"], to: ["a", "c"], startsTicked: false)
        XCTAssertFalse(box.isTicked)
    }
}
