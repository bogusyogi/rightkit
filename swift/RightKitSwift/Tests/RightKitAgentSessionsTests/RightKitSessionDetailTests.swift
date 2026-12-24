#if os(macOS)
import XCTest
@testable import RightKitAgentSessions

final class RightKitSessionDetailTests: XCTestCase {
    func testOnlyAWaitingSessionShowsWhatItWaitsFor() {
        func detail(_ state: RightKitSessionRunState, waitingFor: String?) -> String {
            RightKitAgentSession(id: "a", name: "A", detail: "folder", state: state, waitingFor: waitingFor,
                                 since: Date(timeIntervalSince1970: 0)).shownDetail
        }
        XCTAssertEqual(detail(.waiting, waitingFor: "approval"), "approval")
        XCTAssertEqual(detail(.waiting, waitingFor: ""), "folder")
        XCTAssertEqual(detail(.busy, waitingFor: "approval"), "folder")
    }
}
#endif
