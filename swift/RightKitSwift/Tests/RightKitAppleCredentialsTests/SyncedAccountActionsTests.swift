import Foundation
import XCTest
@testable import RightKitAppleCredentials

final class SyncedAccountActionsTests: XCTestCase {
    private final class Failing: AppleCredentialBackend, @unchecked Sendable {
        let inner = InMemoryAppleCredentialBackend()
        var writeFailure: AppleCredentialError?
        var unreadable: Set<AppleCredentialScope> = []
        var undeletable: Set<AppleCredentialScope> = []

        func status() -> Result<String?, AppleCredentialError> { inner.status() }
        func read(service: String, account: String, scope: AppleCredentialScope) -> Result<Data?, AppleCredentialError> {
            if unreadable.contains(scope) { return .failure(.keychainStatus(-25308)) }
            return inner.read(service: service, account: account, scope: scope)
        }
        func exists(service: String, account: String, scope: AppleCredentialScope) -> Result<Bool, AppleCredentialError> {
            inner.exists(service: service, account: account, scope: scope)
        }
        func write(_ data: Data, service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            if let writeFailure { return .failure(writeFailure) }
            return inner.write(data, service: service, account: account, scope: scope)
        }
        func delete(service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            if undeletable.contains(scope) { return .failure(.keychainStatus(-25308)) }
            return inner.delete(service: service, account: account, scope: scope)
        }
    }

    private struct HostError: Error, Equatable { let status: Int32 }

    private var suite = ""
    private var defaults: UserDefaults!
    private var backend: Failing!
    private var store: AppleCredentialStore!
    private var reconciler: SyncedCredentialReconciler!

    override func setUp() {
        suite = NSTemporaryDirectory() + "rk.accounts.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)!
        backend = Failing()
        store = AppleCredentialStore(service: "test.\(UUID().uuidString)", backend: backend)
        reconciler = SyncedCredentialReconciler(
            store: store, defaults: defaults, enabledDefaultsKey: "sync", deletionRecordBackend: backend)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
    }

    func testEmptyValueRemovesBothCopies() throws {
        try store.write("a", account: "k", scope: .device).get()
        try store.write("b", account: "k", scope: .synced).get()
        try reconciler.save(" \n", account: "k") { HostError(status: $0) }
        XCTAssertNil(try store.read("k", scope: .device).get())
        XCTAssertNil(try store.read("k", scope: .synced).get())
    }

    func testARemovalThatLeavesACopyBehindIsReported() throws {
        let remove = { try self.reconciler.removeEverywhere("k") { HostError(status: $0) } }
        try store.write("v", account: "k", scope: .device).get()
        backend.undeletable = [.synced]
        XCTAssertNoThrow(try remove(), "no synchronized copy is left behind")
        XCTAssertNil(try store.read("k", scope: .device).get())

        try store.write("v", account: "k", scope: .synced).get()
        XCTAssertThrowsError(try remove()) { XCTAssertEqual($0 as? HostError, HostError(status: -25308)) }

        backend.undeletable = [.device]
        try store.write("v", account: "k", scope: .device).get()
        XCTAssertThrowsError(try remove()) { XCTAssertEqual($0 as? HostError, HostError(status: -25308)) }
        XCTAssertEqual(try store.read("k", scope: .device).get(), "v")
    }

    func testKeychainStatusBecomesTheHostsError() {
        backend.writeFailure = .keychainStatus(-25308)
        XCTAssertThrowsError(try reconciler.save("v", account: "k") { HostError(status: $0) }) {
            XCTAssertEqual($0 as? HostError, HostError(status: -25308))
        }
        backend.writeFailure = .missingEntitlement
        XCTAssertThrowsError(try reconciler.save("v", account: "k") { HostError(status: $0) }) {
            XCTAssertEqual($0 as? AppleCredentialError, .missingEntitlement)
        }
    }

    func testPartialFailureKeepsSyncOnAndNamesTheAccount() throws {
        reconciler.setSyncEnabled(true, accounts: [])
        try store.write("v", account: "a", scope: .synced).get()
        backend.writeFailure = .keychainStatus(-1)
        let outcomes = reconciler.setSyncEnabled(false, accounts: [1, 2]) { $0 == 1 ? "a" : "b" }
        XCTAssertEqual(outcomes, [1: .unavailable])
        XCTAssertTrue(reconciler.isSyncEnabled)
    }

    func testAFailedMigrationWriteIsRetriedByTheNextRun() {
        backend.writeFailure = .keychainStatus(-1)
        XCTAssertFalse(reconciler.migrateLegacyValue(
            into: "k", existing: { .success(nil) }, legacy: { .success(Data("old".utf8)) },
            deleteLegacy: { .success(()) }))
        XCTAssertNil(reconciler.read("k"))
        backend.writeFailure = nil
        XCTAssertTrue(reconciler.migrateLegacyValue(
            into: "k", existing: { .success(nil) }, legacy: { .success(Data("old".utf8)) },
            deleteLegacy: { .success(()) }))
        XCTAssertEqual(reconciler.read("k"), "old")
    }

    func testAnUnreadableItemIsNeitherReplacedNorSettled() throws {
        try store.write("new", account: "k", scope: .device).get()
        XCTAssertFalse(reconciler.migrateLegacyValue(
            into: "k", existing: { .failure(.keychainStatus(-25308)) }, legacy: { .success(Data("old".utf8)) },
            deleteLegacy: { .success(()) }))
        XCTAssertEqual(reconciler.read("k"), "new")
        XCTAssertFalse(reconciler.migrateLegacyValue(
            into: "other", existing: { .success(nil) }, legacy: { .failure(.keychainStatus(-25308)) },
            deleteLegacy: { .success(()) }))
        XCTAssertTrue(reconciler.migrateLegacyValue(
            into: "other", existing: { .success(nil) }, legacy: { .success(nil) },
            deleteLegacy: { .success(()) }))
    }

    func testAFailedReadIsNotAnAbsentKey() throws {
        XCTAssertEqual(try reconciler.readResult("k").get(), nil)
        try store.write("v", account: "k", scope: .device).get()
        backend.unreadable = [.device]
        XCTAssertThrowsError(try reconciler.readResult("k").get())
        XCTAssertNil(reconciler.read("k"))
        reconciler.setSyncEnabled(true, accounts: [])
        backend.unreadable = [.synced]
        XCTAssertEqual(try reconciler.readResult("k").get(), "v")
        backend.unreadable = [.synced, .device]
        XCTAssertThrowsError(try reconciler.readResult("k").get())
    }

    func testAMigratedDeviceStaysMarked() {
        let marker = CredentialMigrationMarker(defaults: defaults, key: "migrated")
        XCTAssertFalse(marker.isComplete)
        marker.markComplete()
        XCTAssertTrue(CredentialMigrationMarker(defaults: defaults, key: "migrated").isComplete)
    }
}
