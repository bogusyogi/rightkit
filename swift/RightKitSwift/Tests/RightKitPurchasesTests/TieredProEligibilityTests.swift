import XCTest
@testable import RightKitPurchases

final class TieredProEligibilityTests: XCTestCase {
    func testUpgradeNeedsProofAndOwnedOrBusyBlocksPurchase() {
        XCTAssertFalse(TieredProPurchaseEligibility.canPurchaseFull(
            productAvailable: true, isBusy: false, alreadyComplete: false, isUpgrade: true, upgradeProofReady: false))
        XCTAssertTrue(TieredProPurchaseEligibility.canPurchaseFull(
            productAvailable: true, isBusy: false, alreadyComplete: false, isUpgrade: false, upgradeProofReady: false))
        XCTAssertFalse(TieredProPurchaseEligibility.canPurchaseMobile(
            productAvailable: true, isBusy: false, hasMobileSource: true))
    }
}
