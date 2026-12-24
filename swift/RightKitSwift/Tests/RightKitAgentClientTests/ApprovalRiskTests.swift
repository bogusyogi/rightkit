@testable import RightKitAgentClient
import XCTest

final class ApprovalRiskTests: XCTestCase {
    private func shownRisk(_ label: String?, command: String) -> ToolInteractions.RiskLevel? {
        let request = ApprovalInteractionState.toolApproval(
            id: "1", title: "shell", risk: label, detail: command
        )
        let state = ToolInteractions.approvalState(
            request, offersExecpolicyAmendment: false, exactTarget: { $0 }
        )
        guard case let .approval(approval) = state.current else { return nil }
        return approval.riskLevel
    }

    func testTheSheetShowsTheRatingOfTheEngine() {
        XCTAssertEqual(shownRisk("low", command: "ls"), .low)
        XCTAssertEqual(shownRisk("Medium", command: "ls"), .medium)
        XCTAssertEqual(shownRisk("high", command: "ls"), .high)
    }

    func testARequestWithoutARatingShowsAsHigh() {
        XCTAssertEqual(shownRisk(nil, command: "rm -fr build"), .high)
        XCTAssertEqual(shownRisk("needs-approval", command: "ls"), .high)
    }
}
