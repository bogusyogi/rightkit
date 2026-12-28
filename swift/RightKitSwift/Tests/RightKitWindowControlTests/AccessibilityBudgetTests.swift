import XCTest
@testable import RightKitWindowControl

final class AccessibilityBudgetTests: XCTestCase {
    func testEachCallGetsAtMostWhatIsLeftAndNeverAZeroTimeout() {
        let budget = AccessibilityBudget(total: 120_000_000, perCall: 50_000_000, started: 1_000)
        XCTAssertEqual(budget.timeout(at: 1_000), 0.05)
        XCTAssertEqual(budget.timeout(at: 1_000 + 100_000_000), 0.02)
        XCTAssertNil(budget.timeout(at: 1_000 + 119_000_000))
        XCTAssertNil(budget.timeout(at: 1_000 + 500_000_000))
    }
}
