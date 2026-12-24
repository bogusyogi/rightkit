import XCTest
@testable import RightKitAIUsage

final class UsageSummaryTests: XCTestCase {
    private func snapshot(_ id: String, _ status: UsageStatus, _ windows: [UsageLimitWindow]) -> UsageSnapshot {
        UsageSnapshot(id: id, displayName: id, glyphName: id, fidelity: .official, status: status, windows: windows)
    }

    func testReadsTheFirstThreeUngroupedWindows() {
        let windows = [
            UsageLimitWindow(id: "a", label: "A", usedFraction: 0.254),
            UsageLimitWindow(id: "g", group: "x", label: "G", usedFraction: 0.5),
            UsageLimitWindow(id: "b", label: "B"),
            UsageLimitWindow(id: "c", label: "C", usedFraction: 1),
            UsageLimitWindow(id: "d", label: "D", usedFraction: 0.1),
        ]
        XCTAssertEqual(UsageSummary(of: [snapshot("claude-1", .ok, windows)], prefix: "claude"),
                       .current([.init(label: "A", percent: 25), .init(label: "C", percent: 100)]))
    }

    func testAStaleOrMissingSourceSaysSo() {
        let since = Date(timeIntervalSince1970: 5)
        XCTAssertEqual(UsageSummary(of: [snapshot("codex", .stale(since: since), [])], prefix: "codex"),
                       .stale(since: since, []))
        XCTAssertEqual(UsageSummary(of: [], prefix: "codex"), .notConnected)
    }
}
