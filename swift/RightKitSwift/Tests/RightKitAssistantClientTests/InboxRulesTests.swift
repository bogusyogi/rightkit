import XCTest
@testable import RightKitAssistantClient

final class InboxRulesTests: XCTestCase {
    private func item(_ id: String, state: String = "open", urgent: Bool = false) -> AgentInboxItem {
        AgentInboxItem(
            id: id, finding: "f", rule: "r", state: state, urgent: urgent, created: .now, snoozeUntil: nil,
            evidenceCount: 0, actions: [])
    }

    func testOnlyAnUnfinishedActionOfALiveItemIsOffered() {
        let open = AgentInboxItem.Action(id: "a", label: "l", done: false)
        let done = AgentInboxItem.Action(id: "b", label: "l", done: true)
        XCTAssertTrue(item("1").offers(open))
        XCTAssertTrue(item("1", state: "snoozed").offers(open))
        XCTAssertFalse(item("1").offers(done))
        XCTAssertFalse(item("1", state: "dismissed").offers(open))
        XCTAssertFalse(item("1", state: "handled").offers(open))
    }

    func testUrgencyAndTheFocusedItem() {
        let items = [item("1"), item("2", urgent: true)]
        XCTAssertTrue(items.anyUrgent)
        XCTAssertFalse([item("1")].anyUrgent)
        XCTAssertEqual(items.listed("2"), "2")
        XCTAssertNil(items.listed("3"))
        XCTAssertNil(items.listed(nil))
    }
}
