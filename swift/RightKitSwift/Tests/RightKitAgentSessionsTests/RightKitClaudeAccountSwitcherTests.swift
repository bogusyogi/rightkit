import XCTest
@testable import RightKitAgentSessions

final class RightKitClaudeAccountSwitcherTests: XCTestCase {
    func testSlotsNeedASlotAndALabelAndCurrentFallsBackToActive() {
        let slots = RightKitClaudeAccountSwitcher.slots(from: ["slots": [
            ["slot": "a", "label": "A", "active": true],
            ["slot": "b"],
        ]])
        XCTAssertEqual(slots.map(\.slot), ["a"])
        XCTAssertTrue(slots[0].current)
    }

    func testTickFollowsTheRingAccountByPrefix() {
        let slot = RightKitClaudeAccountSwitcher.Slot(
            slot: "a", label: "A", active: false, current: true, signedIn: true, account: "abcdef")
        XCTAssertTrue(slot.isTicked(ringAccount: nil))
        XCTAssertTrue(slot.isTicked(ringAccount: "abc"))
        XCTAssertFalse(slot.isTicked(ringAccount: "zzz"))
    }

    func testPublishedCountsAddUpAcrossRootsAndExpire() {
        let data = Data(#"{"scanned_ms": 1000000, "found": {"roots": [{"accounts": [{"account": "a", "chats": 2}]}, {"accounts": [{"account": "a", "chats": 3}]}]}}"#.utf8)
        XCTAssertEqual(RightKitClaudeAccountSwitcher.publishedCounts(data, now: Date(timeIntervalSince1970: 1000)), ["a": 5])
        XCTAssertNil(RightKitClaudeAccountSwitcher.publishedCounts(data, now: Date(timeIntervalSince1970: 1601)))
    }
}
