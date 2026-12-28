import XCTest
@testable import RightKitInboxClient

final class InboxViewRulesTests: XCTestCase {
    func testAStopStateThatIsNotKnownHoldsWork() {
        XCTAssertEqual(NeedsAgentHold(stopped: false), .running)
        XCTAssertEqual(NeedsAgentHold(stopped: true), .stopped)
        XCTAssertEqual(NeedsAgentHold(stopped: nil), .unknown)
    }

    func testAChatRowNamesItsClaudeAccountWhenTheEngineSendsOne() throws {
        let row = #"{"id":"a","name":"n","display":"n","device":"d","local":true,"kind":"claude","state":"busy","liveness":"unknown","folder":"","account":"Second"}"#
        let chat = try JSONDecoder().decode(LinkedChatPeer.self, from: Data(row.utf8))
        let words = LinkedChatWording(
            secondsUnit: "s", minutesUnit: "min", hoursUnit: "h", daysUnit: "d", reading: "", off: "",
            chatsOn: { _, _ in "" }, hubNotRunning: "", notSeen: "not seen", ago: { $0 }, justNow: "",
            reached: { _, _ in "" }, lastReached: { $0 }, neverReached: "", offline: { _, _ in "" },
            linked: { _, _, _ in "" }, unlinked: { $0 })
        XCTAssertEqual(LinkedChatFormat(words: words).meta(chat), "Second · busy · not seen")
    }
}
