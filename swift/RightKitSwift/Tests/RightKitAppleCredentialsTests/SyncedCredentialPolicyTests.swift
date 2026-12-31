import Foundation
import XCTest
@testable import RightKitAppleCredentials

final class SyncedCredentialPolicyTests: XCTestCase {
    private let key = "test.sync.enabled"

    private func make() -> (SyncedCredentialReconciler, AppleCredentialStore, UserDefaults) {
        let defaults = UserDefaults(suiteName: NSTemporaryDirectory() + "rk.synced-\(UUID().uuidString)")!
        let backend = InMemoryAppleCredentialBackend()
        let store = AppleCredentialStore(service: "test.\(UUID().uuidString)", backend: backend)
        let reconciler = SyncedCredentialReconciler(
            store: store, defaults: defaults, enabledDefaultsKey: key,
            consent: (account: "sync.consent", marker: "app.sync.v1"), deletionRecordBackend: backend)
        return (reconciler, store, defaults)
    }

    func testDecisionTable() {
        XCTAssertEqual(SyncedCredentialPolicy.decide(remote: nil, local: nil), .nothing)
        XCTAssertEqual(SyncedCredentialPolicy.decide(remote: "r", local: nil), .adoptRemote)
        XCTAssertEqual(SyncedCredentialPolicy.decide(remote: nil, local: "l"), .seedRemote("l"))
        XCTAssertEqual(SyncedCredentialPolicy.decide(remote: "x", local: "x"), .unchanged)
        XCTAssertEqual(SyncedCredentialPolicy.decide(remote: "r", local: "l"), .conflict)
    }

    func testDefaultsOffAndConsentNeverAutoEnables() {
        XCTAssertFalse(SyncedCredentialPolicy.isSyncEnabled(stored: nil))
        XCTAssertFalse(SyncedCredentialPolicy.adoptsAccountConsent(stored: nil, remoteMarkerMatches: true))
        XCTAssertFalse(SyncedCredentialPolicy.adoptsAccountConsent(stored: false, remoteMarkerMatches: true))
        XCTAssertTrue(SyncedCredentialPolicy.adoptsAccountConsent(stored: true, remoteMarkerMatches: false))
    }

    func testNonTextSyncedItemIsUnreadableAndNeverOverwritten() throws {
        let (rec, store, _) = make()
        let binary = Data([0xFF, 0xFE, 0x00, 0x80])
        try store.writeData(binary, account: "pro.bridge", scope: .synced).get()
        try store.write("token", account: "pro.bridge", scope: .device).get()
        XCTAssertEqual(rec.reconcile("pro.bridge"), .unreadable)
        XCTAssertEqual(try store.readData("pro.bridge", scope: .synced).get(), binary)
    }

    func testEnableSeedsRemoteAndPublishesConsent() throws {
        let (rec, store, _) = make()
        try store.write("token", account: "pro.bridge", scope: .device).get()
        let outcomes = rec.setSyncEnabled(true, accounts: ["pro.bridge"])
        XCTAssertEqual(outcomes["pro.bridge"], .seededRemote)
        XCTAssertTrue(rec.isSyncEnabled)
        XCTAssertEqual(try store.read("pro.bridge", scope: .synced).get(), "token")
        XCTAssertEqual(try store.read("sync.consent", scope: .synced).get(), "app.sync.v1")
    }

    func testConflictPreservesBothCopies() throws {
        let (rec, store, _) = make()
        try store.write("remote", account: "pro.bridge", scope: .synced).get()
        try store.write("local", account: "pro.bridge", scope: .device).get()
        XCTAssertEqual(rec.reconcile("pro.bridge"), .conflict)
        XCTAssertEqual(try store.read("pro.bridge", scope: .synced).get(), "remote")
        XCTAssertEqual(try store.read("pro.bridge", scope: .device).get(), "local")
    }

    func testDisableCopiesDownAndKeepsSyncedCopy() throws {
        let (rec, store, defaults) = make()
        try store.write("token", account: "pro.bridge", scope: .synced).get()
        rec.setSyncEnabled(false, accounts: ["pro.bridge"])
        XCTAssertFalse(rec.isSyncEnabled)
        XCTAssertEqual(defaults.object(forKey: key) as? Bool, false)
        XCTAssertEqual(try store.read("pro.bridge", scope: .device).get(), "token")
        XCTAssertEqual(try store.read("pro.bridge", scope: .synced).get(), "token")
    }

    func testReadAndWriteFollowThePolicy() throws {
        let (rec, store, _) = make()
        try rec.write("  device-value \n", account: "a").get()
        XCTAssertEqual(try store.read("a", scope: .device).get(), "device-value")
        XCTAssertNil(try store.read("a", scope: .synced).get())
        rec.setSyncEnabled(true, accounts: [])
        try rec.write("synced-value", account: "a").get()
        XCTAssertEqual(try store.read("a", scope: .synced).get(), "synced-value")
        XCTAssertEqual(rec.read("a"), "synced-value")
        try rec.write("   ", account: "a").get()
        XCTAssertNil(rec.read("a"))
        XCTAssertNil(try store.read("a", scope: .device).get())
    }

    /// Two devices: one iCloud Keychain, a device Keychain each.
    private final class Device: AppleCredentialBackend, @unchecked Sendable {
        let cloud: InMemoryAppleCredentialBackend
        let own = InMemoryAppleCredentialBackend()
        var failsCloudRecords = false
        var failsDates = false
        init(_ cloud: InMemoryAppleCredentialBackend) { self.cloud = cloud }
        private func at(_ scope: AppleCredentialScope) -> InMemoryAppleCredentialBackend { scope == .synced ? cloud : own }
        func status() -> Result<String?, AppleCredentialError> { .success(nil) }
        func read(service: String, account: String, scope: AppleCredentialScope) -> Result<Data?, AppleCredentialError> {
            if failsCloudRecords, service.hasSuffix(".deleted") { return .failure(.unavailable("offline")) }
            return at(scope).read(service: service, account: account, scope: scope)
        }
        func exists(service: String, account: String, scope: AppleCredentialScope) -> Result<Bool, AppleCredentialError> {
            at(scope).exists(service: service, account: account, scope: scope)
        }
        func write(_ data: Data, service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            at(scope).write(data, service: service, account: account, scope: scope)
        }
        func delete(service: String, account: String, scope: AppleCredentialScope) -> Result<Void, AppleCredentialError> {
            at(scope).delete(service: service, account: account, scope: scope)
        }
        func modificationDate(service: String, account: String, scope: AppleCredentialScope) -> Result<Date?, AppleCredentialError> {
            if failsDates { return .failure(.unavailable("offline")) }
            return at(scope).modificationDate(service: service, account: account, scope: scope)
        }
    }

    private func device(_ cloud: InMemoryAppleCredentialBackend) -> (SyncedCredentialReconciler, Device) {
        let backend = Device(cloud)
        let defaults = UserDefaults(suiteName: NSTemporaryDirectory() + "rk.synced-\(UUID().uuidString)")!
        let rec = SyncedCredentialReconciler(
            store: AppleCredentialStore(service: "test.shared", backend: backend), defaults: defaults,
            enabledDefaultsKey: key, deletionRecordBackend: backend)
        return (rec, backend)
    }

    /// B saved a key an hour ago, seeded it and keeps its device copy; A then deletes the key.
    private func deletedOnTheOtherDevice() throws -> (a: SyncedCredentialReconciler, b: SyncedCredentialReconciler, device: Device) {
        let cloud = InMemoryAppleCredentialBackend()
        let (a, _) = device(cloud), (b, backend) = device(cloud)
        backend.own.now = { Date(timeIntervalSinceNow: -3600) }
        try b.write("old-key", account: "openai").get()
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .seededRemote)
        a.setSyncEnabled(true, accounts: ["openai"])
        try a.write("", account: "openai").get()
        return (a, b, backend)
    }

    func testAKeyDeletedOnOneDeviceIsGoneOnTheOther() throws {
        let (a, b, _) = try deletedOnTheOtherDevice()
        XCTAssertNil(b.read("openai"))
        XCTAssertNil(try b.store.read("openai", scope: .device).get())
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .unavailable)
        XCTAssertNil(a.read("openai"))
    }

    func testTurningSyncOnDoesNotPublishADeletedKeyAgain() throws {
        let (a, b, _) = try deletedOnTheOtherDevice()
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .erased)
        XCTAssertNil(try b.store.read("openai", scope: .device).get())
        XCTAssertNil(a.read("openai"))
    }

    func testAKeySavedAfterTheDeletionWinsAndClearsTheRecord() throws {
        let (a, b, backend) = try deletedOnTheOtherDevice()
        b.setSyncEnabled(false, accounts: [])
        backend.own.now = { Date(timeIntervalSinceNow: 60) }
        try b.write("new-key", account: "openai").get()
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .seededRemote)
        XCTAssertEqual(a.read("openai"), "new-key")
        XCTAssertNil(try b.deletionRecords.read("openai", scope: .synced).get())
    }

    func testWithSyncOffTheDeviceCopyStays() throws {
        let (_, b, _) = try deletedOnTheOtherDevice()
        b.setSyncEnabled(false, accounts: [])
        XCTAssertEqual(b.read("openai"), "old-key")
    }

    func testARecordThatCannotBeReadErasesAndPublishesNothing() throws {
        let (_, b, backend) = try deletedOnTheOtherDevice()
        backend.failsCloudRecords = true
        XCTAssertEqual(b.read("openai"), "old-key")
        XCTAssertEqual(b.reconcile("openai"), .unreadable)
        XCTAssertEqual(try b.store.read("openai", scope: .device).get(), "old-key")
        XCTAssertNil(try b.store.read("openai", scope: .synced).get())
    }

    func testARecordOfAnEarlierVersionUsesItsOwnWriteTime() throws {
        let (_, b, _) = try deletedOnTheOtherDevice()
        try b.deletionRecords.write("deleted", account: "openai", scope: .synced).get()
        XCTAssertNil(b.read("openai"))
    }

    /// B turns sync off before A's deletion has reached it: the copying down makes no newer credential.
    func testTurningSyncOffBeforeTheDeletionArrivesDoesNotRenewTheKey() throws {
        let cloud = InMemoryAppleCredentialBackend()
        let (b, backend) = device(cloud)
        cloud.now = { Date(timeIntervalSinceNow: -3600) }
        b.setSyncEnabled(true, accounts: [])
        try b.write("old-key", account: "openai").get()
        // A deleted it half an hour ago; the deletion is still on its way.
        b.setSyncEnabled(false, accounts: ["openai"])
        XCTAssertEqual(b.read("openai"), "old-key")
        try b.store.delete("openai", scope: .synced).get()
        let deleted = SyncedCredentialReconciler.deletionRecord(at: Date(timeIntervalSinceNow: -1800))
        try b.deletionRecords.write(deleted, account: "openai", scope: .synced).get()
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .erased)
        XCTAssertNil(b.read("openai"))
        // A key saved since, with sync off, is a new one.
        b.setSyncEnabled(false, accounts: ["openai"])
        try b.write("new-key", account: "openai").get()
        XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .seededRemote)
        XCTAssertNotNil(backend)
    }

    /// The same text, typed in again after the deletion, is a credential saved after it.
    func testTheSameKeyEnteredAgainAfterTheDeletionStays() throws {
        for removedFirst in [false, true] {
            let cloud = InMemoryAppleCredentialBackend()
            let (b, _) = device(cloud)
            cloud.now = { Date(timeIntervalSinceNow: -3600) }
            b.setSyncEnabled(true, accounts: [])
            try b.write("same-key", account: "openai").get()
            b.setSyncEnabled(false, accounts: ["openai"])
            if removedFirst { try b.write("", account: "openai").get() }
            try b.store.delete("openai", scope: .synced).get()
            let deleted = SyncedCredentialReconciler.deletionRecord(at: Date(timeIntervalSinceNow: -1800))
            try b.deletionRecords.write(deleted, account: "openai", scope: .synced).get()
            try b.write("same-key", account: "openai").get()
            XCTAssertEqual(b.setSyncEnabled(true, accounts: ["openai"])["openai"], .seededRemote)
            XCTAssertEqual(b.read("openai"), "same-key")
        }
    }

    func testSyncStaysOnWhenTheTimeOfTheSyncedCopyCannotBeRead() throws {
        let (b, backend) = device(InMemoryAppleCredentialBackend())
        b.setSyncEnabled(true, accounts: [])
        try b.write("key", account: "openai").get()
        backend.failsDates = true
        XCTAssertEqual(b.setSyncEnabled(false, accounts: ["openai"])["openai"], .unavailable)
        XCTAssertTrue(b.isSyncEnabled)
        XCTAssertNil(try b.store.read("openai", scope: .device).get())
        backend.failsDates = false
        XCTAssertTrue(b.setSyncEnabled(false, accounts: ["openai"]).isEmpty)
        XCTAssertEqual(b.read("openai"), "key")
    }
}
