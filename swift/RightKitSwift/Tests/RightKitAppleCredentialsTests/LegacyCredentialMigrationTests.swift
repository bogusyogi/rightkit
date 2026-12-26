import Foundation
import XCTest
@testable import RightKitAppleCredentials

final class LegacyCredentialMigrationTests: XCTestCase {
    private final class Recording: AppleCredentialBackend, @unchecked Sendable {
        let inner = InMemoryAppleCredentialBackend()
        var failingReads: Set<String> = []
        var failingWrites: Set<String> = []
        var failingDeletes: Set<String> = []
        var changes: [String] = []

        func status() -> Result<String?, AppleCredentialError> { inner.status() }
        func read(service: String, account: String, scope: AppleCredentialScope) -> Result<Data?, AppleCredentialError> {
            if failingReads.contains(service) { return .failure(.keychainStatus(-25308)) }
            return inner.read(service: service, account: account, scope: scope)
        }
        func exists(service: String, account: String, scope: AppleCredentialScope) -> Result<Bool, AppleCredentialError> {
            inner.exists(service: service, account: account, scope: scope)
        }
        func write(_ data: Data, service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            if failingWrites.contains(service) { return .failure(.keychainStatus(-1)) }
            changes.append("write \(service) \(scope.rawValue)")
            return inner.write(data, service: service, account: account, scope: scope)
        }
        func delete(service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            if failingDeletes.contains(service) { return .failure(.keychainStatus(-2)) }
            changes.append("delete \(service) \(scope.rawValue)")
            return inner.delete(service: service, account: account, scope: scope)
        }
        func accounts(service: String, scope: AppleCredentialScope) -> Result<[String], AppleCredentialError> {
            inner.accounts(service: service, scope: scope)
        }
    }

    private struct HostError: Error, Equatable { let status: Int32 }

    private let keys = "test.keys"
    private let records = "test.keys.deleted"
    private var suite = ""
    private var defaults: UserDefaults!
    private var backend: Recording!
    private var store: AppleCredentialStore!
    private var reconciler: SyncedCredentialReconciler!
    private var legacyDeletions = 0

    override func setUp() {
        suite = NSTemporaryDirectory() + "test.migration.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)!
        backend = Recording()
        store = AppleCredentialStore(service: keys, backend: backend)
        reconciler = SyncedCredentialReconciler(
            store: store, defaults: defaults, enabledDefaultsKey: "sync", deletionRecordBackend: backend)
        legacyDeletions = 0
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
    }

    private func turnSyncOn() { reconciler.setSyncEnabled(true, accounts: []) }

    private func hasRecord() throws -> Bool {
        try backend.inner.exists(service: records, account: "api.one", scope: .synced).get()
    }

    private func migrate(deletion: Result<Void, AppleCredentialError> = .success(())) -> Bool {
        reconciler.migrateLegacyValue(
            into: "api.one",
            existing: {
                switch store.readData("api.one", scope: .synced) {
                case .success(nil): return store.readData("api.one", scope: .device)
                case let found: return found
                }
            },
            legacy: { .success(Data("old".utf8)) },
            deleteLegacy: {
                legacyDeletions += 1
                return deletion
            })
    }

    private func remove() throws {
        try reconciler.removeEverywhere("api.one") { HostError(status: $0) }
    }

    func testMigrationWritesOnlyWhenNothingIsStored() {
        XCTAssertTrue(migrate())
        XCTAssertEqual(reconciler.read("api.one"), "old")

        XCTAssertTrue(reconciler.migrateLegacyValue(
            into: "api.one", existing: { .success(Data("old".utf8)) }, legacy: { .success(Data("older".utf8)) },
            deleteLegacy: { .success(()) }))
        XCTAssertEqual(reconciler.read("api.one"), "old")
    }

    func testAKeyDeletedElsewhereIsNotCopiedBack() throws {
        turnSyncOn()
        try reconciler.write("new", account: "api.one").get()
        try remove()
        XCTAssertTrue(migrate())
        XCTAssertNil(reconciler.read("api.one"))
        XCTAssertEqual(legacyDeletions, 1)
    }

    func testAnOldKeyThatCannotBeDeletedStaysPendingAndUncopied() throws {
        turnSyncOn()
        try remove()
        XCTAssertFalse(migrate(deletion: .failure(.keychainStatus(-2))))
        XCTAssertNil(reconciler.read("api.one"))
    }

    func testAnUnreadableDeletionRecordLeavesTheMovePending() throws {
        turnSyncOn()
        backend.failingReads = [records]
        backend.changes = []
        XCTAssertFalse(migrate())
        XCTAssertEqual(backend.changes, [])
        XCTAssertEqual(legacyDeletions, 0)
    }

    func testAPresentKeyWinsOverALeftoverRecord() throws {
        turnSyncOn()
        try remove()
        backend.failingDeletes = [records]
        try reconciler.save("new", account: "api.one") { HostError(status: $0) }
        XCTAssertTrue(try hasRecord())
        XCTAssertTrue(migrate())
        XCTAssertEqual(reconciler.read("api.one"), "new")
        XCTAssertEqual(legacyDeletions, 0)
    }

    func testDeletingRecordsTheDeletionBeforeRemovingTheKey() throws {
        turnSyncOn()
        try reconciler.write("new", account: "api.one").get()
        backend.changes = []
        try remove()
        XCTAssertEqual(backend.changes, [
            "write \(records) synced", "delete \(keys) synced", "delete \(keys) device",
        ])
    }

    func testAFailedRecordFailsTheDeleteAndKeepsTheKey() throws {
        turnSyncOn()
        try reconciler.write("new", account: "api.one").get()
        backend.failingWrites = [records]
        XCTAssertThrowsError(try remove()) { XCTAssertEqual($0 as? HostError, HostError(status: -1)) }
        XCTAssertThrowsError(try reconciler.save(" ", account: "api.one") { HostError(status: $0) })
        XCTAssertEqual(reconciler.read("api.one"), "new")
    }

    func testAFailedKeyRemovalIsReported() throws {
        turnSyncOn()
        try reconciler.write("new", account: "api.one").get()
        backend.failingDeletes = [keys]
        XCTAssertThrowsError(try remove()) { XCTAssertEqual($0 as? HostError, HostError(status: -2)) }
        XCTAssertEqual(reconciler.read("api.one"), "new")
    }

    func testSavingWritesTheKeyBeforeDroppingTheRecord() throws {
        turnSyncOn()
        try remove()
        backend.changes = []
        try reconciler.write("new", account: "api.one").get()
        XCTAssertEqual(backend.changes, ["write \(keys) synced", "delete \(records) synced"])
        XCTAssertFalse(try hasRecord())
    }

    func testAKeySavedWithSyncOffDropsTheRecordWhenSyncComesBackOn() throws {
        turnSyncOn()
        try remove()
        XCTAssertEqual(reconciler.setSyncEnabled(false, accounts: ["api.one"]), [:])
        try reconciler.write("new", account: "api.one").get()
        XCTAssertEqual(reconciler.setSyncEnabled(true, accounts: ["api.one"]), ["api.one": .seededRemote])
        XCTAssertFalse(try hasRecord())
        XCTAssertEqual(reconciler.read("api.one"), "new")
    }

    func testAFailedSaveKeepsTheRecord() throws {
        turnSyncOn()
        try remove()
        backend.failingWrites = [keys]
        XCTAssertThrowsError(try reconciler.save("new", account: "api.one") { HostError(status: $0) })
        XCTAssertTrue(try hasRecord())
    }

    func testARecordIsNeverListedOrReadAsAKey() throws {
        turnSyncOn()
        try remove()
        XCTAssertEqual(try store.accounts(scope: .synced).get(), [])
        XCTAssertEqual(try reconciler.readResult("api.one").get(), nil)
    }

    func testWithSyncOffNoRecordIsWrittenReadOrReported() throws {
        backend.failingReads = [records]
        backend.failingWrites = [records]
        try reconciler.write("new", account: "api.one").get()
        backend.failingDeletes = [keys]
        XCTAssertThrowsError(try remove()) { XCTAssertEqual($0 as? HostError, HostError(status: -2)) }
        XCTAssertEqual(reconciler.read("api.one"), "new")
        backend.failingDeletes = []
        try remove()
        XCTAssertFalse(try hasRecord())
        XCTAssertTrue(migrate())
        XCTAssertEqual(reconciler.read("api.one"), "old")
        XCTAssertEqual(legacyDeletions, 0)
    }
}
