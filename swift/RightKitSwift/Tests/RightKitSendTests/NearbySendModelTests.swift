import XCTest

@testable import RightKitSend

final class NearbySendModelTests: XCTestCase {
    func testAnotherSendsNoticeAndRowNeverDescribeThisRequest() throws {
        let share = try JSONDecoder().decode(
            NearbySendState.self,
            from: Data(
                """
                {"running":true,"sendRequests":{"theirs":"2"},
                 "transfers":[{"id":"2","state":"failed","error":"their reason"}],
                 "notice":{"id":9,"text":"their notice"}}
                """.utf8))
        let wording = NearbySendWording(
            started: "started", sent: "sent", cancelled: "cancelled", failed: "failed",
            sending: "sending")
        XCTAssertEqual(NearbySendModel.line(for: "mine", in: share, wording: wording), "started")
        XCTAssertEqual(NearbySendModel.line(for: "theirs", in: share, wording: wording), "their reason")
    }
}
