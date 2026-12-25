import Foundation
import XCTest
@testable import RightKitAppleCredentials

final class SuiteCredentialStoreTests: XCTestCase {
    func testTheSyncSwitchMovesTheCredentialsAndNeverDeletesTheSyncedCopy() throws {
        let suite = "rightkit.suite-credentials.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let backend = InMemoryAppleCredentialBackend()
        let store = SuiteCredentialStore(
            configuration: SuiteCredentialStoreConfiguration(
                service: "test.suite", accessGroup: nil, syncEnabledDefaultsKey: "sync.enabled",
                syncConsentMarker: "consented", migrationDefaultsKey: "migrated",
                keychainFallback: { _ in "keychain" }),
            defaults: defaults,
            backend: backend)
        let account = SuiteCredentialAccount.providerAPIKey("Groq")
        func stored(_ name: String, _ scope: AppleCredentialScope) throws -> String? {
            try backend.read(service: "test.suite", account: name, scope: scope).get()
                .map { String(decoding: $0, as: UTF8.self) }
        }

        XCTAssertFalse(store.isSyncEnabled)
        try store.write("local", for: account)
        XCTAssertEqual(try stored("api.groq", .device), "local")
        XCTAssertNil(try stored("api.groq", .synced))

        XCTAssertEqual(store.setSyncEnabled(true, accounts: [account]), [account: .seededRemote])
        XCTAssertTrue(store.isSyncEnabled)
        XCTAssertEqual(try stored("api.groq", .synced), "local")
        XCTAssertEqual(try stored("sync.consent", .synced), "consented")
        try store.write("newer", for: account)

        XCTAssertEqual(store.setSyncEnabled(false, accounts: [account]), [:])
        XCTAssertFalse(store.isSyncEnabled)
        XCTAssertEqual(try stored("api.groq", .synced), "newer")
        XCTAssertEqual(try stored("api.groq", .device), "newer")
        XCTAssertEqual(store.read(account), "newer")
    }
}
