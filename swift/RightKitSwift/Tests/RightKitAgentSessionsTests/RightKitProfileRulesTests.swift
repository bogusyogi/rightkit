#if os(macOS)
import XCTest
@testable import RightKitAgentSessions

final class RightKitProfileRulesTests: XCTestCase {
    private func folder(_ name: String) -> URL { URL(fileURLWithPath: "/tmp/home/\(name)") }

    func testOnlyTheDefaultCodexProfileReportsUsage() {
        let extra = RightKitCodexProfile(slug: "work", configDirectory: folder(".codex-work"))
        let standard = RightKitCodexProfile.default(home: folder("user"))
        XCTAssertEqual(RightKitCodexProfile.reportingUsage([extra, standard]), [standard])
        XCTAssertEqual(RightKitCodexProfile.reportingUsage([extra]), [])
    }

    func testOnlyTheDefaultClaudeProfileIsFollowedForAnAccountSwitch() {
        let extra = RightKitClaudeProfile(slug: "work", configDirectory: folder(".claude-work"))
        let standard = RightKitClaudeProfile.default(home: folder("user"))
        XCTAssertEqual(RightKitClaudeProfile.followedForAccountSwitch([extra, standard]), standard)
        XCTAssertNil(RightKitClaudeProfile.followedForAccountSwitch([extra]))
    }
}
#endif
