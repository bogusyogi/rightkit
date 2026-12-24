#if os(macOS)
import XCTest
@testable import RightKitAgentSessions

final class RightKitCompletionChoiceTests: XCTestCase {
    private func session(_ id: String, _ state: RightKitSessionRunState, at: TimeInterval) -> RightKitAgentSession {
        RightKitAgentSession(id: id, name: id, detail: "", state: state, waitingFor: nil,
                             since: Date(timeIntervalSince1970: at))
    }

    func testOnlyTheNewestCompletionIsAnnouncedAndAllAreRecorded() {
        var watcher = RightKitSessionCompletionWatcher<RightKitAgentSession>()
        XCTAssertNil(watcher.newest(["p": [session("a", .busy, at: 1), session("b", .busy, at: 2)]]))
        let done = ["p": [session("a", .idle, at: 1), session("b", .waiting, at: 2)]]
        let event = watcher.newest(done)
        XCTAssertEqual(event?.session.id, "b")
        XCTAssertEqual(event?.reason.pick(finished: 1, blocked: 2), 2)
        XCTAssertNil(watcher.newest(done))
    }

    @MainActor
    func testTurnsInFlightBecomeBusySessionsOnlyWhileWatching() {
        let turn = RightKitPiActivity(id: "pi.a", model: "m", since: Date(timeIntervalSince1970: 1))
        let sessions = RightKitPiActivity.sessions([turn], detail: "d")
        XCTAssertEqual(sessions, [RightKitAgentSession(id: "pi.a", name: "m", detail: "d", state: .busy,
                                                       waitingFor: nil, since: turn.since)])
        XCTAssertEqual(RightKitPiActivity.sessions([turn], detail: "d", watching: false), [])
    }
}
#endif
