import XCTest
@testable import RightKitAgentSessions

final class RightKitConsentFlowTests: XCTestCase {
    func testAnAccountThatCannotSyncYetIsWaitedFor() {
        let data = Data(#"{"accounts": [{"id": "a", "syncable": false}, {"id": "b", "syncable": true, "sessions": 2}, {"id": "c", "sessions": 7}]}"#.utf8)
        XCTAssertEqual(RightKitClaudeAccountOfferFlow.verdict(data, account: "a"), .wait)
        XCTAssertEqual(RightKitClaudeAccountOfferFlow.verdict(data, account: "b"), .missing(5))
        XCTAssertEqual(RightKitClaudeAccountOfferFlow.verdict(data, account: "z"), .unknown)
    }

    func testPluginRowsNeedAHarnessAndAState() {
        let data = Data(#"{"harnesses": [{"harness": "a", "state": "installed"}, {"state": "failed"}]}"#.utf8)
        XCTAssertEqual(RightKitPluginConsentFlow.rows(data)?.map(\.harness), ["a"])
        XCTAssertNil(RightKitPluginConsentFlow.rows(Data("{}".utf8)))
        XCTAssertNil(RightKitPluginConsentFlow.rows(nil))
    }
}
