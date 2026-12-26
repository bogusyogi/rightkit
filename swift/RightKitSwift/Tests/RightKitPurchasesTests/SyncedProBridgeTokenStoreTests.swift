import Foundation
import XCTest
@testable import RightKitAppleCredentials
@testable import RightKitPurchases

final class SyncedProBridgeTokenStoreTests: XCTestCase {
    private func make() -> (SyncedProBridgeTokenStore, SyncedCredentialReconciler, AppleCredentialStore) {
        let defaults = UserDefaults(suiteName: "rightkit.tests.bridge.\(UUID().uuidString)")!
        let backend = InMemoryAppleCredentialBackend()
        let store = AppleCredentialStore(service: "test.\(UUID().uuidString)", backend: backend)
        let reconciler = SyncedCredentialReconciler(
            store: store, defaults: defaults, enabledDefaultsKey: "sync", deletionRecordBackend: backend)
        return (SyncedProBridgeTokenStore(reconciler: reconciler, account: "pro.bridge"), reconciler, store)
    }

    func testNothingIsReadOrWrittenWhileSyncIsOff() throws {
        let (tokens, _, store) = make()
        XCTAssertFalse(tokens.isSyncEnabled)
        try tokens.write("token")
        XCTAssertNil(tokens.read())
        XCTAssertNil(try store.read("pro.bridge", scope: .synced).get())
    }

    func testTheTokenRoundTripsWhileSyncIsOnAndDeleteRemovesBothCopies() throws {
        let (tokens, reconciler, store) = make()
        reconciler.setSyncEnabled(true, accounts: ["pro.bridge"])
        try tokens.write("token")
        XCTAssertEqual(tokens.read(), "token")
        try store.write("token", account: "pro.bridge", scope: .device).get()
        try tokens.delete()
        XCTAssertNil(tokens.read())
        XCTAssertNil(try store.read("pro.bridge", scope: .device).get())
    }
}
