import XCTest
@testable import RightKitInboxClient

final class InboxViewRulesTests: XCTestCase {
    func testAStopStateThatIsNotKnownHoldsWork() {
        XCTAssertEqual(NeedsAgentHold(stopped: false), .running)
        XCTAssertEqual(NeedsAgentHold(stopped: true), .stopped)
        XCTAssertEqual(NeedsAgentHold(stopped: nil), .unknown)
    }
}
