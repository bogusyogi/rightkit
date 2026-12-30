import Foundation
import XCTest
@testable import RightKitVaultProvider

// Enrolment order and removal, with a fake root-key store. No Keychain and no App Group container is touched.

private final class FakeRootKeys: RootKeyStore, @unchecked Sendable {
    let protection: RootKeyProtection
    var storeCalls = 0
    var removeCalls = 0
    var removeFails = false
    var present = false
    var onStore: () -> Void = {}

    init(protection: RootKeyProtection) {
        self.protection = protection
    }

    func store(_ key: Data) throws {
        storeCalls += 1
        onStore()
    }
    func read(reason: String) async throws -> Data { throw ProviderError.verificationFailed }
    func exists() -> Bool { present }
    func remove() throws {
        removeCalls += 1
        if removeFails { throw ProviderError.failed("the root key could not be removed") }
    }
}

private let testConfiguration = ProviderConfiguration(
    appGroupID: "group.invalid.rightkit.vaultprovider.test",
    keychainAccessGroup: "TEST.invalid",
    rootKeyNamespace: "invalid.rightkit.vaultprovider.test",
    rootKeyAccount: "root-key",
    vaultFileName: "vault-copy.bin"
)

final class EnrollmentTests: XCTestCase {
    func testInstallRefusesAWeakerKeyBeforeAnythingIsStored() {
        let keys = FakeRootKeys(protection: .userPresenceWithBiometricGate)
        let enrollment = VaultCopyEnrollment(configuration: testConfiguration, rootKeys: keys)
        XCTAssertThrowsError(try enrollment.install(sealedVault: Data([1]), rootKey: Data(repeating: 2, count: 32))) { error in
            XCTAssertEqual(error as? EnrollmentError,
                           EnrollmentError.protectionTooWeak(have: .userPresenceWithBiometricGate, need: .biometryCurrentSet))
        }
        XCTAssertEqual(keys.storeCalls, 0)
    }

    func testRemovalAttemptsTheKeyEvenWhenTheCopyCannotBeReached() {
        let keys = FakeRootKeys(protection: .biometryCurrentSet)
        let enrollment = VaultCopyEnrollment(vaultURL: nil, rootKeys: keys)
        XCTAssertThrowsError(try enrollment.remove()) { error in
            XCTAssertEqual(error as? EnrollmentError, .containerUnavailable)
        }
        XCTAssertEqual(keys.removeCalls, 1)
    }

    func testInstallStoresNoFirstKey() throws {
        let url = try temporaryVaultURL()
        let keys = FakeRootKeys(protection: .biometryCurrentSet)
        try VaultCopyEnrollment(vaultURL: url, rootKeys: keys)
            .install(sealedVault: Data([1]), rootKey: Data(repeating: 2, count: 32))
        XCTAssertEqual(keys.storeCalls, 0)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
    }

    func testInstallWritesTheCopyBeforeTheKeyIsStored() throws {
        let url = try temporaryVaultURL()
        let keys = FakeRootKeys(protection: .biometryCurrentSet)
        keys.present = true
        try Data([0]).write(to: url)
        var copyPresentAtStore = false
        keys.onStore = { copyPresentAtStore = FileManager.default.fileExists(atPath: url.path) }
        try VaultCopyEnrollment(vaultURL: url, rootKeys: keys)
            .install(sealedVault: Data([1]), rootKey: Data(repeating: 2, count: 32))
        XCTAssertEqual(keys.storeCalls, 1)
        XCTAssertTrue(copyPresentAtStore)
    }

    func testAFailedKeyRemovalStillRemovesTheCopyAndIsThrown() throws {
        let url = try temporaryVaultURL()
        let keys = FakeRootKeys(protection: .biometryCurrentSet)
        let enrollment = VaultCopyEnrollment(vaultURL: url, rootKeys: keys)
        try Data([0]).write(to: url)
        try enrollment.install(sealedVault: Data([1]), rootKey: Data(repeating: 2, count: 32))
        keys.removeFails = true
        XCTAssertThrowsError(try enrollment.remove()) { error in
            XCTAssertEqual(error as? ProviderError, .failed("the root key could not be removed"))
        }
        XCTAssertEqual(keys.removeCalls, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    private func temporaryVaultURL() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: directory) }
        return directory.appendingPathComponent("vault-copy.bin", isDirectory: false)
    }
}
