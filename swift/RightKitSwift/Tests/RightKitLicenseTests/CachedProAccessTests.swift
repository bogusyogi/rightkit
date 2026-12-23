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
        store.saveStoreKitEntitlement(productID: "x")
        XCTAssertTrue(store.isActive)
        XCTAssertEqual(store.snapshot.source, .storeKit)
        store.clearStoreKitEntitlement()
        XCTAssertFalse(store.isActive)
        XCTAssertNil(store.snapshot.productID)
    }
}
