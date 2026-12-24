import XCTest
@testable import RightKitPresentation

final class SendCardRulesTests: XCTestCase {
    func testTheShelfStandsAloneOnlyWithNothingElse() {
        XCTAssertTrue(SendCardRules.showsShelf(hasTransfer: false, hasRows: false, hasShelf: true))
        XCTAssertFalse(SendCardRules.showsShelf(hasTransfer: true, hasRows: false, hasShelf: true))
        XCTAssertFalse(SendCardRules.showsShelf(hasTransfer: false, hasRows: true, hasShelf: true))
        XCTAssertFalse(SendCardRules.showsShelf(hasTransfer: false, hasRows: false, hasShelf: false))
    }

    func testProgressShowsOnlyWhileActiveAndStaysInRange() {
        XCTAssertNil(SendCardRules.shownProgress(isActive: false, fraction: 0.5))
        XCTAssertEqual(SendCardRules.shownProgress(isActive: true, fraction: nil), 0)
        XCTAssertEqual(SendCardRules.shownProgress(isActive: true, fraction: -1), 0)
        XCTAssertEqual(SendCardRules.shownProgress(isActive: true, fraction: 2), 1)
        XCTAssertEqual(SendCardRules.shownProgress(isActive: true, fraction: 0.5), 0.5)
    }
}
