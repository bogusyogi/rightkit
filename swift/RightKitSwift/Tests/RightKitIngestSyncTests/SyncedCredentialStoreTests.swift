import Foundation
import RightKitAppleCredentials
import XCTest
@testable import RightKitIngestSync

final class SyncedCredentialStoreTests: XCTestCase {
    func testALeftoverCopyOfADeletedTokenIsNotSentBack() throws {
        let suite = NSTemporaryDirectory() + "rk.ingest-credentials.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let backend = InMemoryAppleCredentialBackend()
        let configuration = IngestCredentialConfiguration(
            accessGroup: "group", service: "test.ingest", syncEnabledDefaultsKey: "sync",
            syncConsentMarker: "v1", keychainErrorMessage: { "\($0)" })
        let credentials = AppleSyncedCredentialStore(
            configuration: configuration, defaults: defaults, service: nil, backend: backend)
        let items = AppleCredentialStore(service: "test.ingest", backend: backend)

        credentials.setSyncEnabled(true, accounts: [])
        try credentials.write("token", for: .proBridge)
        credentials.removeEverywhere(.proBridge)
        // What a device that had sync off still holds after another one deleted the token.
        try items.write("token", account: "pro.bridge", scope: .device).get()

        XCTAssertEqual(credentials.setSyncEnabled(true, accounts: [.proBridge]), [.proBridge: .conflict])
        XCTAssertNil(try items.read("pro.bridge", scope: .synced).get())
        XCTAssertEqual(try items.read("pro.bridge", scope: .device).get(), "token")
    }
}
