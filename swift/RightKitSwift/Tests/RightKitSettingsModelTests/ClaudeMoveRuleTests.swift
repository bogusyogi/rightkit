import XCTest
@testable import RightKitSettingsModel

final class ClaudeMoveRuleTests: XCTestCase {
    @MainActor
    func testARunningTargetBlocksTheMove() {
        func plan(running: Bool) -> SettingsClaudeMovePlan {
            SettingsClaudeMovePlan(from: "a", to: "b", wouldAdd: 1, wouldUpdateIfNewer: 0, planId: "p", targetRunning: running)
        }
        XCTAssertTrue(SettingsClaudeMoveModel.canMove(plan(running: false)))
        XCTAssertFalse(SettingsClaudeMoveModel.canMove(plan(running: true)))
    }
}
