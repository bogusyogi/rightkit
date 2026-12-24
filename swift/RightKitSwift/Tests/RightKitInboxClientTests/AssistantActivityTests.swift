#if os(macOS)
import XCTest
@testable import RightKitInboxClient

final class AssistantActivityTests: XCTestCase {
    func testTheStateTakesTheFirstThatApplies() {
        XCTAssertEqual(
            AssistantActivityState(needs: 1, phase: .waitingOnYou, tasks: ["waiting-user", "waiting-user"]), .needsYou(2))
        XCTAssertEqual(AssistantActivityState(needs: 0, phase: .hearing, tasks: ["running"]), .listening)
        XCTAssertEqual(AssistantActivityState(needs: 0, phase: .working, tasks: ["cancel-requested"]), .cancelling)
        XCTAssertEqual(AssistantActivityState(needs: nil, phase: nil, tasks: ["leased"]), .working)
        XCTAssertEqual(AssistantActivityState(needs: nil, phase: .typed, tasks: []), .done)
        XCTAssertEqual(AssistantActivityState(needs: nil, phase: nil, tasks: []), .unknown)
        XCTAssertEqual(AssistantActivityState(needs: 0, phase: .idle, tasks: []), .resting)
    }

    func testAChangedRequestIsAnotherCard() {
        XCTAssertEqual(NeedsPromptFlow.Card.need(id: "a", revision: 1, kind: nil, purpose: "").key, "need:a:1")
        XCTAssertEqual(
            NeedsPromptFlow.Card.approval(id: "a", digest: "d", summary: "", narrow: true).key, "approval:a:d")
    }
}
#endif
