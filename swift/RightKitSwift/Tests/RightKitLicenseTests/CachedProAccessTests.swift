import XCTest
@testable import RightKitLicense

final class CachedProAccessTests: XCTestCase {
    func testAccessIsClosedUntilSavedAndClosedAgainAfterClear() throws {
        let suite = NSTemporaryDirectory() + "cached-pro-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = CachedProAccessStore(
            keys: CachedProAccessKeys(active: "a", source: "s", productID: "p", verifiedAt: "v"),
            defaults: defaults
        )
        XCTAssertFalse(store.isActive)
        defaults.set("garbage", forKey: "a")
        XCTAssertFalse(store.isActive)
        XCTAssertFalse(store.entitles(licenseIsPro: false))
        XCTAssertTrue(store.entitles(licenseIsPro: true))
        store.saveStoreKitEntitlement(productID: "x")
        XCTAssertTrue(store.isActive)
        XCTAssertTrue(store.entitles(licenseIsPro: false))
        XCTAssertEqual(store.snapshot.source, .storeKit)
        store.clearStoreKitEntitlement()
        XCTAssertFalse(store.isActive)
        XCTAssertNil(store.snapshot.productID)
    }
}
