#if os(macOS)
import XCTest
@testable import RightKitLauncher

final class RightKitCardListTests: XCTestCase {
    func testNeighbouringMembersStackOnTheirHead() {
        let items = ["s1", "m1", "m1", "x", "m1"]
        let runs = RightKitCardRuns.group(items, head: { $0 == "s1" ? "a" : nil },
                                          member: { $0 == "m1" ? "a" : nil })
        XCTAssertEqual(runs, [0..<3, 3..<4, 4..<5])
    }

    func testMovingReordersOrDeclines() {
        XCTAssertEqual(RightKitListOrder.moving("a", to: 2, in: ["a", "b", "c"]), ["b", "c", "a"])
        XCTAssertNil(RightKitListOrder.moving("a", to: 0, in: ["a", "b"]))
        XCTAssertNil(RightKitListOrder.moving("z", to: 0, in: ["a", "b"]))
    }

    func testPickStandsAloneTogglesOrAdds() {
        var picked: Set<Int> = []
        picked.rightKitPick(1, adding: false)
        picked.rightKitPick(2, adding: true)
        XCTAssertEqual(picked, [1, 2])
        picked.rightKitPick(2, adding: false)
        XCTAssertEqual(picked, [2])
        picked.rightKitPick(2, adding: false)
        XCTAssertEqual(picked, [])
    }
}
#endif
