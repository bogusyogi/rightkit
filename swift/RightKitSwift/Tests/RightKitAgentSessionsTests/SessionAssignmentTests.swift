#if os(macOS)
import XCTest
@testable import RightKitAgentSessions

@MainActor
final class SessionAssignmentTests: XCTestCase {
    private func monitor(_ name: String) -> RightKitClaudeSessionMonitor {
        RightKitClaudeSessionMonitor(
            directory: URL(fileURLWithPath: "/tmp/\(name)/sessions"), queueLabel: "test.assignment.\(name)",
            cadence: RightKitActivityCadence(revealed: Notification.Name("test-revealed")) { $0 },
            labels: { RightKitClaudeSurfaceLabels(desktop: "d", vsCode: "v", agent: "a", terminal: "t") })
    }

    private func profile(_ name: String, account: String?) -> (id: String, sessions: URL, projects: URL, account: String?) {
        (name, URL(fileURLWithPath: "/tmp/\(name)/sessions"), URL(fileURLWithPath: "/tmp/\(name)/projects"), account)
    }

    func testOneProfileIsLeftAlone() {
        let only = monitor("a")
        var asked = 0
        func home() -> URL { asked += 1; return URL(fileURLWithPath: "/tmp/home") }
        let named = RightKitClaudeSessionOwnership.assign(
            to: [only], profiles: [profile("a", account: "x")], home: home(), isShown: { _ in true })
        XCTAssertNil(named)
        XCTAssertNil(only.ownership)
        XCTAssertEqual(asked, 0)
    }

    func testEachOfSeveralMonitorsGetsItsOwnInOrder() {
        let monitors = [monitor("a"), monitor("b")]
        let named = RightKitClaudeSessionOwnership.assign(
            to: monitors, profiles: [profile("a", account: "x"), profile("b", account: nil)],
            home: URL(fileURLWithPath: "/tmp/home"), isShown: { _ in true })
        XCTAssertEqual(named, 1)
        XCTAssertEqual(monitors.map { $0.ownership?.own.path }, ["/tmp/a/sessions", "/tmp/b/sessions"])
    }

    func testTheSessionsFolderIsInsideClaudeDesktopsData() {
        XCTAssertEqual(
            RightKitClaudeDesktopSessionIndex.sessionsFolder(home: URL(fileURLWithPath: "/tmp/home")).path,
            "/tmp/home/Library/Application Support/Claude/claude-code-sessions")
        XCTAssertEqual(
            RightKitClaudeDesktopSessionIndex.supportFolder(home: URL(fileURLWithPath: "/tmp/home")).path,
            "/tmp/home/Library/Application Support/Claude")
    }
}
#endif
