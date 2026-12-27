#if canImport(CryptoKit) && canImport(AuthenticationServices) && !os(watchOS)
import CryptoKit
import Foundation
import XCTest
@testable import RightKitVaultProvider

// MARK: - Test Fakes

private actor ReadGate {
    private var held: CheckedContinuation<Void, Never>?
    private var watcher: CheckedContinuation<Void, Never>?

    func pass() async {
        await withCheckedContinuation { continuation in
            held = continuation
            watcher?.resume()
            watcher = nil
        }
    }

    func reached() async {
        if held != nil { return }
        await withCheckedContinuation { watcher = $0 }
    }

    func open() {
        held?.resume()
        held = nil
    }
}

private final class MockChooserKeyStore: ChooserKeySessionStore, @unchecked Sendable {
    var protection: RootKeyProtection = .biometryCurrentSet
    var present = true
    var indexPresent = true
    var storedKey = Data(repeating: 0x11, count: 32)
    var storedIndexKey = Data(repeating: 0x22, count: 32)
    var readFailure: ProviderError?
    var readGate: ReadGate?
    var makeReadData: (@Sendable () -> Data)?
    var readReasons: [String] = []
    var pairReadReasons: [String] = []
    var removeCount = 0
    var removeIndexCount = 0

    func store(_ key: Data) throws { storedKey = key; present = true }
    func storeIndexKey(_ key: Data) throws { storedIndexKey = key; indexPresent = true }
    func read(reason: String) async throws -> Data {
        readReasons.append(reason)
        if let readGate { await readGate.pass() }
        if let readFailure { throw readFailure }
        if let makeReadData { return makeReadData() }
        return storedKey
    }
    func readVaultAndIndexKeys(reason: String) async throws -> (vaultKey: Data, indexKey: Data) {
        pairReadReasons.append(reason)
        if let readFailure { throw readFailure }
        return (storedKey, storedIndexKey)
    }
    func exists() -> Bool { present }
    func indexKeyExists() -> Bool { indexPresent }
    func remove() throws { removeCount += 1; present = false }
    func removeIndexKey() throws { removeIndexCount += 1; indexPresent = false }
}

private final class IndexedOnlyLibrary: IndexedChooserLibrary, @unchecked Sendable {
    private struct UnexpectedFullOpen: Error {}
    var indexedCalls: [String] = []
    var indexedReply = """
    {"version":1,"passkeys":[],"passwords":[{"record_id":"r1","title":"Example","user":"alice","origins":["https://example.com"]}]}
    """
    var indexedFailure: ProviderError?

    func checkABI() throws {}
    func open(path: String, key: Data) throws -> Int { throw UnexpectedFullOpen() }
    func close(_ vault: Int) {}
    func identities(_ vault: Int) throws -> Data { throw UnexpectedFullOpen() }
    func passwordFill(_ vault: Int, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data { throw UnexpectedFullOpen() }
    func passkeyAssert(_ vault: Int, rpID: String, clientDataHash: Data, credentialID: Data, userVerified: Bool) throws -> Data { throw UnexpectedFullOpen() }
    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String, password: String) throws -> Data { throw UnexpectedFullOpen() }
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String, userVerified: Bool) throws -> Data { throw UnexpectedFullOpen() }
    func indexedPasswordCandidates(vaultPath: String, indexPath: String, vaultKey: Data, indexKey: Data, serviceURL: String) throws -> Data {
        indexedCalls.append("\(serviceURL)|\(vaultKey.count)|\(indexKey.count)")
        if let indexedFailure { throw indexedFailure }
        return Data(indexedReply.utf8)
    }
}

private final class FullFakeVaultLibrary: VaultCopyItemLibrary, VaultCopyEnrolLibrary, @unchecked Sendable {
    var identitiesJSON = """
    {"version":1,"passwords":[{"record_id":"login_1","title":"GitHub","user":"alice@example.com","origins":["https://github.com"]}],
     "passkeys":[{"record_id":"pk_1","rp_id":"webauthn.io","user_name":"alice","user_display_name":"Alice","credential_id":"AQID","user_handle":"BAU","fillable":true}]}
    """
    var fillItemsJSON = #"{"cards":[{"record_id":"card_1","title":"Corp Card","cardholder":"Alice","last_four":"4242"}],"addresses":[]}"#
    var passwordFillJSON = #"{"user":"alice@example.com","password":"synthetic-password"}"#
    var cardFillJSON = #"{"cardholder":"Alice","number":"4111111111114242","expiry":"12/30","cvc":"123"}"#
    var generatedJSON = #"{"password":"Synthetic!Gen99"}"#
    var savedJSON = #"{"id":"login_2"}"#
    var createdPasskeyJSON = #"{"response_json":"{\"id\":\"AQID\",\"response\":{\"attestationObject\":\"BAUG\"}}"}"#
    var enrolledKey = Data(repeating: 0x33, count: 32)
    var calls: [String] = []

    func checkABI() throws {}
    func open(path: String, key: Data) throws -> Int { calls.append("open"); return 1 }
    func close(_ vault: Int) { calls.append("close") }
    func identities(_ vault: Int) throws -> Data { calls.append("identities"); return Data(identitiesJSON.utf8) }
    func passwordFill(_ vault: Int, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data {
        calls.append("passwordFill")
        return Data(passwordFillJSON.utf8)
    }
    func selectedPasswordFill(path: String, key: Data, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data {
        calls.append("selectedPasswordFill")
        return Data(passwordFillJSON.utf8)
    }
    func passkeyAssert(_ vault: Int, rpID: String, clientDataHash: Data, credentialID: Data, userVerified: Bool) throws -> Data {
        calls.append("passkeyAssert")
        return Data(#"{}"#.utf8)
    }
    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String, password: String) throws -> Data {
        calls.append("saveLogin")
        return Data(savedJSON.utf8)
    }
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String, userVerified: Bool) throws -> Data {
        calls.append("createPasskey")
        return Data(createdPasskeyJSON.utf8)
    }
    func fillItems(_ vault: Int) throws -> Data { calls.append("fillItems"); return Data(fillItemsJSON.utf8) }
    func cardFill(_ vault: Int, recordID: String) throws -> Data { calls.append("cardFill"); return Data(cardFillJSON.utf8) }
    func addressFill(_ vault: Int, recordID: String, addressID: String) throws -> Data {
        calls.append("addressFill")
        return Data(#"{"lines":["1 Way"],"line1":"1 Way","line2":null,"city":"City","region":"R","postal_code":"10001","country":"US"}"#.utf8)
    }
    func generatePassword(optionsJSON: String) throws -> Data { calls.append("generate"); return Data(generatedJSON.utf8) }
    func enrol(path: String, password: String, secretKey: String) throws -> Data { calls.append("enrol"); return enrolledKey }
}

private actor RecordingIdentityStore: IdentityStoreClient {
    var enabled = true
    var replaceGate: ReadGate?
    var clearGate: ReadGate?
    private(set) var replaces: [[IdentityRecord]] = []
    private(set) var clears = 0
    private(set) var events: [String] = []

    init(replaceGate: ReadGate? = nil, clearGate: ReadGate? = nil) {
        self.replaceGate = replaceGate
        self.clearGate = clearGate
    }

    func isEnabled() async -> Bool { enabled }
    func replaceAll(_ records: [IdentityRecord]) async throws {
        await replaceGate?.pass()
        replaces.append(records)
        events.append("replace")
    }
    func removeAll() async throws {
        await clearGate?.pass()
        clears += 1
        events.append("clear")
    }
    func remove(_ records: [IdentityRecord]) async throws {}
}

// MARK: - Tests

@available(iOS 17.0, macOS 14.0, *)
final class VaultViewModelsTests: XCTestCase {
    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return dir
    }

    // MARK: 1. TOTP (RFC 6238 Vectors)

    func testTOTPMatchesRFC6238VectorsAndParsesOtpauthURI() throws {
        // RFC 6238 Appendix B test secrets at t = 59s (counter = 1), 8 digits
        let sha1Secret = Data("12345678901234567890".utf8)
        let sha1Config = try TOTPConfiguration(secret: sha1Secret, algorithm: .sha1, digits: 8, period: 30)
        XCTAssertEqual(TOTPGenerator.generate(configuration: sha1Config, at: Date(timeIntervalSince1970: 59)).code, "94287082")

        let sha256Secret = Data("12345678901234567890123456789012".utf8)
        let sha256Config = try TOTPConfiguration(secret: sha256Secret, algorithm: .sha256, digits: 8, period: 30)
        XCTAssertEqual(TOTPGenerator.generate(configuration: sha256Config, at: Date(timeIntervalSince1970: 59)).code, "46119246")

        let uri = "otpauth://totp/Ward:alice@example.com?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Ward&digits=6&period=30"
        let parsed = try TOTPConfiguration(parsing: uri)
        XCTAssertEqual(parsed.issuer, "Ward")
        XCTAssertEqual(parsed.account, "alice@example.com")
        let reading = TOTPGenerator.generate(configuration: parsed, at: Date(timeIntervalSince1970: 59))
        XCTAssertEqual(reading.code, "287082")
        XCTAssertEqual(reading.formattedCode, "287 082")
        XCTAssertEqual(reading.remainingSeconds, 1)
    }

    // MARK: 2. Indexed Chooser Path (Bounded, Strictly Read-Only)

    func testIndexedChooserQueriesIndexInSingleBiometricSessionWithoutOpeningFullVault() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        let indexURL = dir.appendingPathComponent("chooser.rkidx")
        try Data([1]).write(to: vaultURL)
        try Data([2]).write(to: indexURL)

        let keys = MockChooserKeyStore()
        let library = IndexedOnlyLibrary()
        let backend = VaultCopyBackend(
            library: library,
            vaultURL: vaultURL,
            rootKeys: keys,
            indexURL: indexURL,
            chooserKeys: keys
        )

        let candidates = try await backend.passwordCandidates(forServiceURLs: ["https://Example.com/login"])
        XCTAssertEqual(candidates.map(\.recordID), ["r1"])
        XCTAssertEqual(keys.pairReadReasons.count, 1)
        XCTAssertTrue(keys.readReasons.isEmpty)
        XCTAssertEqual(library.indexedCalls, ["https://example.com|32|32"])

        // Missing/stale index fails closed — never falls back to opening the full vault.
        library.indexedFailure = .needsApp(.vaultKeyMismatch)
        do {
            _ = try await backend.passwordCandidates(forServiceURLs: ["https://example.com"])
            XCTFail("expected fail-closed refusal")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.vaultKeyMismatch))
        }

        // Passkey registration always hands off to host app (strictly read-only extension).
        do {
            _ = try await backend.registerPasskey(PasskeyRegistrationRequest(
                rpID: "example.com", clientDataHash: Data(count: 32), userName: "alice",
                userHandle: Data([1]), supportedAlgorithms: [-7]
            ))
            XCTFail("extension must never write passkeys")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.registrationOnThisPath))
        }
    }

    // MARK: 3. Read-Only AutoFill View Model & Passkey Handoff

    @MainActor
    func testReadOnlyAutoFillModelFiltersCandidatesAndBuildsHostHandoffURL() throws {
        let model = ReadOnlyAutoFillProviderModel(hostAppScheme: "ward")
        XCTAssertTrue(model.isStrictlyReadOnly)
        model.showCandidates([
            PasswordIdentityRecord(recordID: "1", title: "GitHub", user: "alice", origins: ["https://github.com"]),
            PasswordIdentityRecord(recordID: "2", title: "Fastmail", user: "bob", origins: ["https://fastmail.com"]),
        ])
        model.searchQuery = "git"
        XCTAssertEqual(model.filteredCandidates.map(\.recordID), ["1"])

        model.showPasskeyRegistrationHandoff(rpID: "webauthn.io", userName: "alice@example.com")
        let url = try XCTUnwrap(model.handoffURL)
        let parsed = try XCTUnwrap(PasskeyRegistrationHandoff.parse(url: url, expectedScheme: "ward"))
        XCTAssertEqual(parsed, PasskeyRegistrationHandoff(rpID: "webauthn.io", userName: "alice@example.com"))
    }

    // MARK: 4. Biometric Session Lock Lifecycle & Unlock/Lock Race

    @MainActor
    func testSessionLockControllerHandlesUnlockBackgroundTimeoutAndBiometryInvalidation() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([9]).write(to: vaultURL)

        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }

        final class TestClock: @unchecked Sendable {
            var current = Date(timeIntervalSince1970: 1_000)
        }
        let clock = TestClock()
        let controller = VaultSessionLockController(
            vaultURL: vaultURL,
            rootKeys: keys,
            syncHost: host,
            identityStore: store,
            enrolLibrary: library,
            backgroundGraceSeconds: 10,
            inactivityTimeoutSeconds: 60,
            now: { clock.current }
        )
        XCTAssertEqual(controller.phase, .locked)

        let unlocked = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(unlocked)
        XCTAssertTrue(controller.isUnlocked)
        let replacesAfterUnlock = await store.replaces.count
        XCTAssertEqual(replacesAfterUnlock, 1)

        // Background beyond grace locks automatically on return.
        controller.didEnterBackground()
        clock.current = clock.current.addingTimeInterval(15)
        let lockedOnReturn = await controller.didBecomeActive()
        XCTAssertTrue(lockedOnReturn)
        XCTAssertEqual(controller.phase, .locked)

        // Biometrics changed clears identity store and enters biometricsInvalidated.
        keys.readFailure = .needsApp(.biometricsChanged)
        let retry = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(retry)
        XCTAssertEqual(controller.phase, .biometricsInvalidated)
        let clearsAfterInvalidation = await store.clears
        XCTAssertEqual(clearsAfterInvalidation, 1)
    }

    @MainActor
    func testLockDuringInFlightBiometricUnlockLeavesControllerLockedAndDiscardsKey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([7]).write(to: vaultURL)

        let gate = ReadGate()
        let keys = MockChooserKeyStore()
        keys.readGate = gate
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL,
            rootKeys: keys,
            syncHost: host,
            identityStore: store,
            enrolLibrary: library
        )

        // Begin biometric unlock; wait until rootKeys.read is actively suspended.
        let unlockTask = Task { await controller.unlockWithBiometry(reason: "Unlock") }
        await gate.reached()
        XCTAssertEqual(controller.phase, .unlocking)

        // Lock while the biometric Keychain read is still in flight.
        await controller.lock()
        XCTAssertEqual(controller.phase, .locked)

        // Release the in-flight read: it MUST NOT overwrite .locked with .unlocked.
        await gate.open()
        let didUnlock = await unlockTask.value
        XCTAssertFalse(didUnlock)
        XCTAssertFalse(controller.isUnlocked)
        XCTAssertEqual(controller.phase, .locked)
        let replacesCount = await store.replaces.count
        XCTAssertEqual(replacesCount, 0)

        do {
            _ = try await controller.withActiveRootKey { $0 }
            XCTFail("active root key must not be retained after overtaken unlock")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.notEnrolled))
        }

        // Subsequent clean unlock succeeds after the race has settled.
        keys.readGate = nil
        let cleanUnlock = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(cleanUnlock)
        XCTAssertTrue(controller.isUnlocked)
    }

    @MainActor
    func testLockZeroizesActiveRootKeyBufferInPlaceWithoutCopyOnWrite() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([4]).write(to: vaultURL)

        // 1. Valid 32-byte key returned as a no-copy buffer: held in activeRootKey while unlocked,
        //    then zeroed in place (no CoW copy) when lock() runs.
        let keyLen = 32
        let ptr32 = UnsafeMutableRawPointer.allocate(byteCount: keyLen, alignment: 1)
        defer { ptr32.deallocate() }
        ptr32.initializeMemory(as: UInt8.self, repeating: 0xAB, count: keyLen)
        let rawAddr32 = UInt(bitPattern: ptr32)

        let keys = MockChooserKeyStore()
        keys.makeReadData = {
            let p = UnsafeMutableRawPointer(bitPattern: rawAddr32)!
            return Data(bytesNoCopy: p, count: keyLen, deallocator: .none)
        }
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL,
            rootKeys: keys,
            syncHost: host,
            identityStore: store,
            enrolLibrary: library
        )

        let unlocked = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(unlocked)
        let bytesWhileUnlocked = Array(UnsafeBufferPointer(start: ptr32.assumingMemoryBound(to: UInt8.self), count: keyLen))
        XCTAssertEqual(bytesWhileUnlocked, Array(repeating: UInt8(0xAB), count: keyLen))

        await controller.lock()
        let bytesAfterLock = Array(UnsafeBufferPointer(start: ptr32.assumingMemoryBound(to: UInt8.self), count: keyLen))
        XCTAssertEqual(bytesAfterLock, Array(repeating: UInt8(0), count: keyLen))

        // 2. Wrong-length 64-byte no-copy buffer returned by a store is also zeroed in place on rejection.
        let badLen = 64
        let ptr64 = UnsafeMutableRawPointer.allocate(byteCount: badLen, alignment: 1)
        defer { ptr64.deallocate() }
        ptr64.initializeMemory(as: UInt8.self, repeating: 0xCD, count: badLen)
        let rawAddr64 = UInt(bitPattern: ptr64)
        keys.makeReadData = {
            let p = UnsafeMutableRawPointer(bitPattern: rawAddr64)!
            return Data(bytesNoCopy: p, count: badLen, deallocator: .none)
        }

        let rejected = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(rejected)
        XCTAssertEqual(controller.phase, .locked)
        let badBytesAfterReject = Array(UnsafeBufferPointer(start: ptr64.assumingMemoryBound(to: UInt8.self), count: badLen))
        XCTAssertEqual(badBytesAfterReject, Array(repeating: UInt8(0), count: badLen))
    }

    @MainActor
    func testAnUnwrappedKeyOfTheWrongLengthEndsThePassphraseUnlock() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let library = FullFakeVaultLibrary()
        library.enrolledKey = Data(repeating: 0x33, count: 31)
        let controller = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil, enrolLibrary: library)
        let unlocked = await controller.enrolWithPassphrase(password: "p", secretKey: "s")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(controller.phase, .biometricsInvalidated)
        XCTAssertNotNil(controller.lastError)
    }

    @MainActor
    func testSignOutDuringInFlightSyncHostRefreshWaitsAndLeavesNoVaultCopyOrKeychainKey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)

        let replaceGate = ReadGate()
        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore(replaceGate: replaceGate)
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL,
            rootKeys: keys,
            syncHost: host,
            identityStore: store,
            enrolLibrary: library
        )

        // Start unlock; wait until ProviderSyncHost's refresh is actively held in flight.
        let unlockTask = Task { await controller.unlockWithBiometry(reason: "Unlock") }
        await replaceGate.reached()

        // Invoke signOut while the refresh is held in flight.
        let signOutTask = Task { try await controller.signOut() }
        await Task.yield()
        XCTAssertEqual(controller.phase, .unpaired)
        XCTAssertFalse(controller.isUnlocked)

        // An unlock or enrolment asked for before the copy and key are gone is refused, or it would write them back.
        let unlockedAgain = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlockedAgain)
        let enrolledAgain = await controller.enrolWithPassphrase(password: "p", secretKey: "s")
        XCTAssertFalse(enrolledAgain)
        XCTAssertEqual(controller.phase, .unpaired)

        // Release the in-flight refresh; signOut must wait for it and then wipe file, key, and identities.
        await replaceGate.open()
        try await signOutTask.value
        let didUnlock = await unlockTask.value

        XCTAssertFalse(didUnlock)
        XCTAssertEqual(controller.phase, .unpaired)
        XCTAssertFalse(controller.isUnlocked)
        XCTAssertFalse(FileManager.default.fileExists(atPath: vaultURL.path))
        XCTAssertFalse(keys.exists())
        XCTAssertEqual(keys.removeCount, 1)
        let events = await store.events
        XCTAssertEqual(events, ["replace", "clear"])
    }

    @MainActor
    func testAnUnlockAskedForDuringSignOutIsRefused() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let gate = ReadGate()
        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore(clearGate: gate)
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: library)
        let unlocked = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(unlocked)

        let signOut = Task { try await controller.signOut() }
        await gate.reached()

        let again = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(again)
        XCTAssertEqual(controller.lastError, "Sign-out is still finishing.")

        await gate.open()
        try await signOut.value
        XCTAssertFalse(FileManager.default.fileExists(atPath: vaultURL.path))
        XCTAssertFalse(keys.exists())
    }

    @MainActor
    func testANewVaultIsRefusedWhileAnUnlockIsReadingTheOldKey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let gate = ReadGate()
        let keys = MockChooserKeyStore()
        keys.readGate = gate
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: library)
        let oldKey = keys.storedKey
        let unlock = Task { await controller.unlockWithBiometry(reason: "Unlock") }
        await gate.reached()

        do {
            try await controller.adoptEnrolledVault(sealedVault: Data([9]), rootKey: Data(repeating: 0x33, count: 32))
            XCTFail("the unlock would write the old key over the new one")
        } catch let error as ProviderError {
            guard case .failed = error else { return XCTFail("unexpected error \(error)") }
        }
        let enrolled = await controller.enrolWithPassphrase(password: "p", secretKey: "s")
        XCTAssertFalse(enrolled)

        await gate.open()
        let unlocked = await unlock.value
        XCTAssertTrue(unlocked)
        XCTAssertEqual(keys.storedKey, oldKey)
        XCTAssertEqual(try Data(contentsOf: vaultURL), Data([8]))
    }

    @MainActor
    func testAnUnlockAskedForWhileANewVaultIsInstalledCannotBringTheOldKeyBack() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let gate = ReadGate()
        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore(replaceGate: gate)
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: library)
        let newKey = Data(repeating: 0x33, count: 32)
        let adopt = Task { try await controller.adoptEnrolledVault(sealedVault: Data([9]), rootKey: newKey) }
        await gate.reached()

        let unlocked = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(keys.readReasons, [])

        await gate.open()
        try await adopt.value
        XCTAssertTrue(controller.isUnlocked)
        XCTAssertEqual(keys.storedKey, newKey)
        let active = try await controller.withActiveRootKey { Data($0.map { $0 }) }
        XCTAssertEqual(active, newKey)
    }

    @MainActor
    func testCancellingAnUnlockAskedForWhileOpenLeavesNoKey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: library)
        var locks = 0
        controller.registerOnLock { locks += 1 }
        let opened = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(opened)

        keys.readFailure = .userCancelled
        let again = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(again)
        XCTAssertEqual(controller.phase, .locked)
        XCTAssertFalse(controller.isUnlocked)
        XCTAssertEqual(locks, 1)
        do {
            _ = try await controller.withActiveRootKey { $0 }
            XCTFail("a session that is not open must not hold a key")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.notEnrolled))
        }
        let before = await store.replaces.count
        await controller.notifyVaultMutated()
        let after = await store.replaces.count
        XCTAssertEqual(after, before)
    }

    @MainActor
    func testAFailedEnrolmentAskedForWhileOpenLeavesNoKey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: library)
        var locks = 0
        controller.registerOnLock { locks += 1 }
        let opened = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(opened)

        library.enrolledKey = Data([1])
        let enrolled = await controller.enrolWithPassphrase(password: "p", secretKey: "s")
        XCTAssertFalse(enrolled)
        XCTAssertEqual(controller.phase, .biometricsInvalidated)
        XCTAssertFalse(controller.isUnlocked)
        XCTAssertEqual(locks, 1)
        do {
            _ = try await controller.withActiveRootKey { $0 }
            XCTFail("a session that is not open must not hold a key")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.notEnrolled))
        }
        let before = await store.replaces.count
        await controller.notifyVaultMutated()
        let after = await store.replaces.count
        XCTAssertEqual(after, before)
    }

    // MARK: 5. Vault Browser & Generator View Models

    @MainActor
    func testBrowserLoadsItemsRevealsClearsOnLockAndCreatesHostPasskey() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([3]).write(to: vaultURL)

        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store)
        _ = await session.unlockWithBiometry(reason: "Unlock")

        let writer = VaultWriter(library: library, vaultURL: vaultURL, rootKeys: keys)
        let browser = VaultBrowserViewModel(library: library, vaultURL: vaultURL, session: session, writer: writer)
        await browser.reload()
        XCTAssertEqual(browser.items.count, 3)

        browser.searchQuery = "github"
        XCTAssertEqual(browser.filteredItems.map(\.recordID), ["login_1"])

        let login = try XCTUnwrap(browser.filteredItems.first)
        await browser.revealPassword(for: login)
        XCTAssertEqual(browser.revealedPassword?.password, "synthetic-password")

        // Locking wipes revealed secrets and loaded items immediately.
        await session.lock()
        XCTAssertNil(browser.revealedPassword)
        XCTAssertTrue(browser.items.isEmpty)

        // Re-unlock and create a passkey in the host app via VaultWriter.
        _ = await session.unlockWithBiometry(reason: "Unlock")
        do {
            _ = try await browser.createPasskey(VaultPasskeyDraft(rpID: "example.com", userName: "alice"))
            XCTFail("a passkey without the website's request must be refused")
        } catch let error as ProviderError {
            guard case .refused = error else { return XCTFail("unexpected error \(error)") }
        }
        let created = try await browser.createPasskey(
            VaultPasskeyDraft(rpID: "example.com", userName: "alice", clientDataHash: Data(repeating: 7, count: 32)))
        XCTAssertEqual(created.credentialID, Data([1, 2, 3]))

        // Generator delegates to Rust FFI library.
        let generator = VaultPasswordGeneratorViewModel(library: library)
        generator.generate()
        XCTAssertEqual(generator.generatedPassword, "Synthetic!Gen99")
    }
}
#endif
