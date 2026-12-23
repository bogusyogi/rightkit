import Foundation
import XCTest
@testable import RightKitAppleCredentials

final class LegacyCredentialMigrationTests: XCTestCase {
    func testMigrationWritesOnlyWhenNothingIsStored() {
        let store = AppleCredentialStore(service: "test.\(UUID().uuidString)", backend: InMemoryAppleCredentialBackend())
        let suite = NSTemporaryDirectory() + "test.migration.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let reconciler = SyncedCredentialReconciler(store: store, defaults: defaults, enabledDefaultsKey: "sync")

        reconciler.migrateLegacyValue(into: "api.one", existing: { .success(nil) }, legacy: { .success(Data("old".utf8)) })
        XCTAssertEqual(reconciler.read("api.one"), "old")

        reconciler.migrateLegacyValue(into: "api.one", existing: { .success(Data("old".utf8)) }, legacy: { .success(Data("older".utf8)) })
        XCTAssertEqual(reconciler.read("api.one"), "old")
    }
}
