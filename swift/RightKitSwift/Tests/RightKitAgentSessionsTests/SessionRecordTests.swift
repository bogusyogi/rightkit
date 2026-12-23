#if os(macOS)
import Foundation
import XCTest
@testable import RightKitAgentSessions

final class SessionRecordTests: XCTestCase {
    private let labels = RightKitClaudeSurfaceLabels(desktop: "D", vsCode: "V", agent: "A", terminal: "T")

    func testRecordStateAndSurface() throws {
        let record = try XCTUnwrap(RightKitClaudeSessionRecord(
            json: ["pid": 7, "cwd": "/w/work", "status": "busy", "entrypoint": "claude-vscode",
                   "startedAt": 2000],
            labels: labels))
        XCTAssertEqual(record.session.id, "claude.7")
        XCTAssertEqual(record.session.state, .busy)
        XCTAssertEqual(record.session.detail, "V · work")
        XCTAssertEqual(record.startedAt, Date(timeIntervalSince1970: 2))
        XCTAssertTrue(record.reportsStatus)
    }

    func testCodexThreadLabelSkipsTheInjectedBlock() {
        let thread = RightKitCodexThread(id: "a", rollout: nil, name: nil,
                                         preview: "<context>\nx\n</context>\nFix the build",
                                         cwd: "/w/repo", parentID: nil, isHelper: false)
        XCTAssertEqual(thread.label(fallback: "Codex"), "Fix the build")
    }
}
#endif
