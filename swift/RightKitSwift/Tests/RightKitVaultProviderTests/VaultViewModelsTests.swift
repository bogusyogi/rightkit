#if canImport(CryptoKit) && canImport(AuthenticationServices) && !os(watchOS)
import CryptoKit
import Foundation
#if os(macOS)
import AppKit
#endif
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

    var storeFailure: ProviderError?
    var removeFails = false
    var storeCount = 0
    /// The item is written and the call still fails.
    var storeFailsAfterWriting = false
    var indexStoreFails = false
    var removals: [String] = []

    func store(_ key: Data) throws {
        storeCount += 1
        if let storeFailure { throw storeFailure }
        storedKey = key
        present = true
        if storeFailsAfterWriting { throw ProviderError.unavailable }
    }
    func storeIndexKey(_ key: Data) throws {
        if indexStoreFails { throw ProviderError.unavailable }
        storedIndexKey = key
        indexPresent = true
    }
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
    func remove() throws {
        removeCount += 1
        removals.append("root")
        if removeFails { throw ProviderError.unavailable }
        present = false
    }
    func removeIndexKey() throws {
        removeIndexCount += 1
        removals.append("index")
        if removeFails { throw ProviderError.unavailable }
        indexPresent = false
    }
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
    var itemsAnswer = "{}"
    var itemsRequests: [String] = []
    /// Runs inside the call, on the thread that makes it.
    var onItems: (@Sendable () -> Void)?

    func vaultItems(path: String, key: Data, requestJSON: Data) throws -> Data {
        onItems?()
        itemsRequests.append(String(decoding: requestJSON, as: UTF8.self))
        return Data(itemsAnswer.utf8)
    }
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
    var updateMatchJSON = #"{"match":null}"#
    func loginUpdateCandidate(path: String, key: Data, targetJSON: String, username: String) throws -> Data {
        calls.append("loginUpdateCandidate")
        return Data(updateMatchJSON.utf8)
    }
    func updateLogin(path: String, key: Data, targetJSON: String, recordID: String, revision: UInt64,
                     username: String, password: String) throws -> Data {
        calls.append("updateLogin \(recordID) \(revision)")
        return Data(#"{"id":"login_1"}"#.utf8)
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
    /// Set to make every other password a wrong one.
    var rightPassword: String?
    var enrolFailure: ProviderError?
    func enrol(path: String, password: String) throws -> Data {
        calls.append("enrol")
        if let enrolFailure { throw enrolFailure }
        if let rightPassword, password != rightPassword { throw ProviderError.needsApp(.vaultKeyMismatch) }
        return enrolledKey
    }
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

    var removalFails = false
    func failRemoval(_ fails: Bool) { removalFails = fails }
    func isEnabled() async -> Bool { enabled }
    func replaceAll(_ records: [IdentityRecord]) async throws {
        await replaceGate?.pass()
        replaces.append(records)
        events.append("replace")
    }
    func removeAll() async throws {
        await clearGate?.pass()
        if removalFails { throw ProviderError.unavailable }
        clears += 1
        events.append("clear")
    }
    func remove(_ records: [IdentityRecord]) async throws {}
}

// MARK: - Tests

private final class CallCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var calls = 0
    var count: Int { lock.withLock { calls } }
    func add() { lock.withLock { calls += 1 } }
}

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

    @MainActor
    func testARotationDuringAFaceIDReadBeatsTheOldKeyItReleases() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("{}".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let keys = MockChooserKeyStore()
        let gate = ReadGate()
        let fresh = Data(repeating: 0x44, count: 32)
        keys.readGate = gate
        keys.makeReadData = { Data(repeating: 0x11, count: 32) }
        let session = VaultSessionLockController(vaultURL: url, rootKeys: keys, syncHost: nil,
                                                 identityStore: RecordingIdentityStore(),
                                                 enrolLibrary: FullFakeVaultLibrary())
        let unlock = Task { await session.unlockWithBiometry(reason: "Unlock") }
        await gate.reached()
        try await session.adoptRotatedRootKey(fresh)
        await gate.open()
        let opened = await unlock.value
        XCTAssertTrue(opened)
        let held = try await session.withActiveRootKey { $0 }
        XCTAssertEqual(held, fresh)
        XCTAssertEqual(keys.storedKey, fresh)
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
        let unlocked = await controller.enrolWithPassphrase(password: "p")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(controller.phase, .locked)
        XCTAssertNotNil(controller.lastError)
    }

    @MainActor
    func testAFailedEnrolmentWithNoStoredKeyStaysLocked() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let keys = MockChooserKeyStore()
        keys.present = false
        let library = FullFakeVaultLibrary()
        library.enrolledKey = Data([1])
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: nil, enrolLibrary: library)
        let enrolled = await controller.enrolWithPassphrase(password: "p")
        XCTAssertFalse(enrolled)
        XCTAssertEqual(controller.phase, .locked)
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
        let enrolledAgain = await controller.enrolWithPassphrase(password: "p")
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
        let enrolled = await controller.enrolWithPassphrase(password: "p")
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
        let enrolled = await controller.enrolWithPassphrase(password: "p")
        XCTAssertFalse(enrolled)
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
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: FullFakeVaultLibrary(),
                                                 verifier: FakeVerifier())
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

    /// Holds each call inside the library until `release` is signalled.
    private func holdItems(_ library: FullFakeVaultLibrary) -> (entered: XCTestExpectation, release: DispatchSemaphore) {
        let entered = expectation(description: "inside the library")
        entered.assertForOverFulfill = false
        let release = DispatchSemaphore(value: 0)
        library.onItems = {
            XCTAssertFalse(Thread.isMainThread)
            entered.fulfill()
            XCTAssertEqual(release.wait(timeout: .now() + 5), .success)
        }
        return (entered, release)
    }

    @MainActor
    private func unlockedItems() async throws
        -> (VaultItemsModel<FullFakeVaultLibrary>, FullFakeVaultLibrary, VaultSessionLockController) {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([3]).write(to: vaultURL)
        let library = FullFakeVaultLibrary()
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil,
                                                 identityStore: RecordingIdentityStore(), enrolLibrary: FullFakeVaultLibrary())
        _ = await session.unlockWithBiometry(reason: "Unlock")
        return (VaultItemsModel(library: library, vaultURL: vaultURL, session: session), library, session)
    }

    @MainActor
    func testALockDuringALoadLeavesNothingInTheModelAndThrows() async throws {
        let (model, library, session) = try await unlockedItems()
        library.itemsAnswer = #"{"tabs":[],"folders":[],"rows":[],"total":0,"trashed":0,"more":0}"#
        try await model.browse()
        XCTAssertNotNil(model.page)
        let held = holdItems(library)
        let load = Task { @MainActor in try await model.browse() }
        await fulfillment(of: [held.entered], timeout: 5)
        await session.lock()
        held.release.signal()
        do {
            try await load.value
            XCTFail("expected the load to throw")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.notEnrolled))
        }
        XCTAssertNil(model.page)
    }

    @MainActor
    func testALockDuringAWriteKeepsItsAnswerAndAWaitingWriteIsNotRun() async throws {
        let (model, library, session) = try await unlockedItems()
        library.itemsAnswer = #"{"id":"item_1"}"#
        let held = holdItems(library)
        let first = Task { @MainActor in try await model.save(VaultItemDraft(kind: "note", title: "One")) }
        await fulfillment(of: [held.entered], timeout: 5)
        let second = Task { @MainActor in try await model.trash("item_2") }
        // Lets the second reach its wait.
        for _ in 0..<20 { await Task.yield() }
        await session.lock()
        _ = await session.unlockWithBiometry(reason: "Unlock")
        held.release.signal()
        let saved = try await first.value
        XCTAssertEqual(saved, "item_1")
        XCTAssertEqual(session.vaultMutations, 1)
        do {
            try await second.value
            XCTFail("expected the waiting write to be refused")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.notEnrolled))
        }
        XCTAssertEqual(library.itemsRequests.count, 1)
        XCTAssertNil(model.page)
        XCTAssertNil(model.detail)
        XCTAssertTrue(model.revealed.isEmpty)
    }

    @MainActor
    func testARequestWaitsForTheOneBeforeIt() async throws {
        let (model, library, _) = try await unlockedItems()
        library.itemsAnswer = #"{"id":"item_1"}"#
        let held = holdItems(library)
        // Counted as it enters: one that did not wait would be seen here while the first is held.
        let entered = CallCounter()
        let hold = library.onItems
        library.onItems = {
            entered.add()
            hold?()
        }
        let first = Task { @MainActor in try await model.trash("item_1") }
        await fulfillment(of: [held.entered], timeout: 5)
        let second = Task { @MainActor in try await model.restore("item_1") }
        let givenUp = Task { @MainActor in try await model.trash("item_2") }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(entered.count, 1)
        givenUp.cancel()
        held.release.signal()
        held.release.signal()
        try await first.value
        try await second.value
        do {
            try await givenUp.value
            XCTFail("a request that was given up while it waited must not run")
        } catch {
            XCTAssertTrue(error is CancellationError)
        }
        XCTAssertEqual(library.itemsRequests.map { $0.contains(#""op":"trash""#) }, [true, false])
    }

    func testAOneTimeCodeIsVerifiedWithWordsOfItsOwn() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([3]).write(to: vaultURL)
        let keys = MockChooserKeyStore()
        let backend = VaultCopyBackend(library: FakePhoneVaultLibrary(), vaultURL: vaultURL, rootKeys: keys)
        _ = try? await backend.oneTimeCode(recordID: "login_1", serviceURL: "https://github.com")
        XCTAssertEqual(keys.readReasons, ["Verify to fill a one-time code"])
    }

    func testImportAnswersReadWithAndWithoutNotes() throws {
        let preview = #"{"counts":[],"already_present":0,"other_content":0,"unreadable":0,"failed":0"#
        let done = #"{"saved":0,"skipped":0,"failed":[],"rejected":0"#
        let decoder = JSONDecoder()
        XCTAssertNil(try decoder.decode(VaultImportPreview.self, from: Data((preview + "}").utf8)).notes)
        XCTAssertNil(try decoder.decode(VaultImportResult.self, from: Data((done + "}").utf8)).notes)
        let told = #","notes":["left out"]}"#
        XCTAssertEqual(try decoder.decode(VaultImportPreview.self, from: Data((preview + told).utf8)).notes, ["left out"])
        XCTAssertEqual(try decoder.decode(VaultImportResult.self, from: Data((done + told).utf8)).notes, ["left out"])
    }

    @MainActor
    func testItemsModelPassesRequestsOnAndDropsRevealedValuesOnLock() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([3]).write(to: vaultURL)
        let library = FullFakeVaultLibrary()
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil,
                                                 identityStore: RecordingIdentityStore(), enrolLibrary: FullFakeVaultLibrary())
        _ = await session.unlockWithBiometry(reason: "Unlock")
        let model = VaultItemsModel(library: library, vaultURL: vaultURL, session: session)

        library.itemsAnswer = #"{"id":"item_1","template":"note","title":"Example","kind":"note","username":null,"origins":[],"folder":"col_1","updated_at":1,"editable":true,"fields":[],"secrets":[{"name":"note","label":null,"revealable":true}]}"#
        try await model.open("item_1")
        library.itemsAnswer = #"{"value":"synthetic-note"}"#
        try await model.reveal("note")
        XCTAssertEqual(model.revealed["note"], "synthetic-note")
        XCTAssertTrue(library.itemsRequests.last?.contains(#""op":"reveal""#) == true)

        // A write leaves nothing of the item that was open: it may no longer be what is stored.
        library.itemsAnswer = #"{"items":["item_9"],"kept":0}"#
        let purged = try await model.purgeDue()
        XCTAssertEqual(purged.items, ["item_9"])
        XCTAssertTrue(library.itemsRequests.last?.contains(#""op":"purge_due""#) == true)
        XCTAssertTrue(model.revealed.isEmpty)
        XCTAssertNil(model.detail)

        library.itemsAnswer = #"{"id":"item_1","template":"note","title":"Example","kind":"note","username":null,"origins":[],"folder":"col_1","updated_at":1,"editable":true,"fields":[],"secrets":[]}"#
        try await model.open("item_1")
        XCTAssertNotNil(model.detail)
        await session.lock()
        XCTAssertTrue(model.revealed.isEmpty)
        XCTAssertNil(model.detail)
    }

    // MARK: 6. Pairing, Recovery, and Sync FFI Bridge Controllers

    @MainActor
    func testPairingControllerDelegatesToFFIRequiresUserCodeEntryAndPersistsDeviceKeys() async throws {
        let bridge = MockVaultSyncFFIBridge()
        let transport = RecordingVaultHTTPTransport()
        let deviceStore = InMemoryDeviceKeyStore()
        let controller = VaultPairingController(bridge: bridge, transport: transport, deviceKeys: deviceStore)

        let slot = "00112233445566778899aabbccddeeff"
        let secret = "ffeeddccbbaa99887766554433221100"
        try await controller.begin(
            invitation: "RPI1~acct_pair~\(slot)~\(secret)",
            serverOrigin: "https://sync.example.com"
        )
        XCTAssertEqual(controller.phase, .waitingForOffer(account: "acct_pair", slot: slot, deviceID: "dev_new_1"))
        XCTAssertEqual(transport.requests.map(\.path), ["/v2/pair/\(slot)/messages"])
        XCTAssertEqual(transport.requests.first?.authorization, "Pair \(secret)")

        // Offer arrives via relay -> FFI computes SAS code + reveal.
        transport.enqueue(path: "/v2/pair/\(slot)/messages?after=0", body: """
        {"messages":[{"n":1,"from":"approver","kind":"offer","body":"{\\"approver\\":\\"root_1\\",\\"root\\":\\"root_1\\",\\"nonceApprover\\":\\"00112233445566778899aabbccddeeff\\"}"}]}
        """)
        let gotOffer = try await controller.pollForOffer()
        XCTAssertTrue(gotOffer)
        XCTAssertEqual(
            controller.phase,
            .awaitingCodeConfirmation(displayedCode: "654321", approver: "root_1", rootDevice: "root_1")
        )

        // Wrong code (status 12) sets the mismatch error message without bypassing or burning on first attempt.
        bridge.expectedPairingCode = "654321"
        XCTAssertThrowsError(try controller.confirmCode(userEnteredCode: "000000"))
        XCTAssertEqual(
            controller.phase,
            .awaitingCodeConfirmation(displayedCode: "654321", approver: "root_1", rootDevice: "root_1")
        )
        XCTAssertEqual(controller.lastError, "That code does not match. Check the approving device and try again.")
        XCTAssertTrue(bridge.closedPairingHandles.isEmpty)

        // User-entered matching code confirms via FFI.
        try controller.confirmCode(userEnteredCode: "654321")
        XCTAssertEqual(controller.phase, .awaitingBundle(rootDevice: "root_1"))
        XCTAssertEqual(bridge.confirmedCodes, ["000000", "654321"])

        // Keychain failure during finishWithBundle keeps the pairing handle open so retry succeeds without losing enrollment.
        deviceStore.failNextSave = true
        do {
            _ = try await controller.completeWithDraftAndBundle(
                draftJSON: Data(#"{"seq":2}"#.utf8),
                bundleJSON: Data(#"{"roster":[],"sealed":"deadbeef"}"#.utf8)
            )
            XCTFail("expected first Keychain save to fail")
        } catch {}
        XCTAssertTrue(bridge.closedPairingHandles.isEmpty)
        XCTAssertNil(try deviceStore.loadDeviceState(account: "acct_pair"))

        // Retrying finishWithBundle with a DIFFERENT bundle is refused (SHA-256 bound), keeping the handle open.
        XCTAssertThrowsError(
            try controller.finishWithBundle(bundleJSON: Data(#"{"roster":[],"sealed":"cafebabe"}"#.utf8))
        )
        XCTAssertTrue(bridge.closedPairingHandles.isEmpty)
        XCTAssertNil(try deviceStore.loadDeviceState(account: "acct_pair"))

        // Retrying finishWithBundle with the IDENTICAL bundle succeeds idempotently, persists device keys, and closes the handle once.
        let completion = try controller.finishWithBundle(bundleJSON: Data(#"{"roster":[],"sealed":"deadbeef"}"#.utf8))
        XCTAssertEqual(completion.deviceID, "dev_new_1")
        XCTAssertEqual(completion.rootKey, Data(repeating: 0x42, count: 32))
        let persisted = try XCTUnwrap(try deviceStore.loadDeviceState(account: "acct_pair"))
        XCTAssertEqual(persisted.signSeed, Data(repeating: 0x51, count: 32))
        XCTAssertEqual(persisted.encSeed, Data(repeating: 0x52, count: 32))
        XCTAssertEqual(bridge.closedPairingHandles, [1])

        // Double cancel after close does not double-close the FFI handle.
        controller.cancel()
        controller.cancel()
        XCTAssertEqual(bridge.closedPairingHandles, [1])

        // Status 10 (RKVP_DENIED) burns the pairing session and closes its handle.
        let burnBridge = MockVaultSyncFFIBridge()
        burnBridge.confirmCodeFailureStatus = 10
        let burnController = VaultPairingController(bridge: burnBridge, transport: transport, deviceKeys: deviceStore)
        try await burnController.begin(
            invitation: "RPI1~acct_pair~\(slot)~\(secret)",
            serverOrigin: "https://sync.example.com"
        )
        try await burnController.receiveOffer(
            offerJSON: Data(#"{"approver":"root_1","root":"root_1","nonceApprover":"00112233445566778899aabbccddeeff"}"#.utf8)
        )
        XCTAssertThrowsError(try burnController.confirmCode(userEnteredCode: "999999"))
        XCTAssertEqual(burnController.phase, .burned)
        XCTAssertEqual(burnController.lastError, "Too many wrong codes. Start pairing again.")
        XCTAssertEqual(burnBridge.closedPairingHandles, [1])
    }

    @MainActor
    func testRecoveryControllerPersistsDeviceKeysBeforeEnrollAndRollsBackOnServerFailure() async throws {
        let bridge = MockVaultSyncFFIBridge()
        let transport = RecordingVaultHTTPTransport()
        let deviceStore = InMemoryDeviceKeyStore()
        let controller = VaultRecoveryController(bridge: bridge, transport: transport, deviceKeys: deviceStore)

        transport.enqueue(path: "/v2/recovery/challenge", body: #"{"challenge":"\#(String(repeating: "ab", count: 32))","audience":"https://evil.example","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/recovery/session", body: #"{"token":"rec-tok-1","expiresAt":1700000900000,"scope":"recovery"}"#)
        transport.enqueue(path: "/v2/recovery/bundle", body: #"{"meta":{"format":"rightpass-vault/1"},"roster":[{"seq":1}],"generation":2,"statements":[]}"#)

        let info = try await controller.beginAndFetchBundle(
            account: "acct_rec",
            recoveryCode: "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            serverOrigin: "https://sync.example.com"
        )
        XCTAssertEqual(info.generation, 2)
        // Audience passed to Rust MUST be caller's validated origin, NEVER the server's claimed audience.
        let signJSON = try XCTUnwrap(bridge.lastRecoveryChallengeJSON)
        let signObj = try XCTUnwrap(try JSONSerialization.jsonObject(with: signJSON) as? [String: Any])
        XCTAssertEqual(signObj["audience"] as? String, "https://sync.example.com")

        // Verify device keys are ALREADY persisted BEFORE /v2/recovery/enroll is sent, and enroll uses real JSON objects.
        var keysPersistedBeforeEnrollPost = false
        var enrollBodyHadObjectEntryAndStatement = false
        transport.onSend = { request in
            if request.path == "/v2/recovery/enroll" {
                keysPersistedBeforeEnrollPost = (try? deviceStore.loadDeviceState(account: "acct_rec")) != nil
                if let body = request.body,
                   let obj = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
                   obj["entry"] is [String: Any],
                   obj["statement"] is [String: Any] {
                    enrollBodyHadObjectEntryAndStatement = true
                }
            }
        }
        transport.enqueue(path: "/v2/recovery/enroll", statusCode: 201, body: #"{"outcome":"appended","generation":3}"#)

        let result = try await controller.completeEnrollment(
            rootKey: Data(repeating: 0x7a, count: 32),
            rootDevice: "root_1",
            kitGeneration: 2
        )
        XCTAssertTrue(keysPersistedBeforeEnrollPost)
        XCTAssertTrue(enrollBodyHadObjectEntryAndStatement)
        XCTAssertEqual(result.generation, 3)
        XCTAssertEqual(result.newRecoveryCode, "RPR1-NEWW-CODE-0000-1111-2222-3333-4444")
        XCTAssertNotNil(try deviceStore.loadDeviceState(account: "acct_rec"))
        XCTAssertEqual(bridge.closedRecoveryHandles, [2])

        // If /v2/recovery/enroll fails, pre-persisted device keys are rolled back cleanly.
        let rollbackStore = InMemoryDeviceKeyStore()
        let rollbackTransport = RecordingVaultHTTPTransport()
        rollbackTransport.enqueue(path: "/v2/recovery/challenge", body: #"{"challenge":"\#(String(repeating: "ab", count: 32))","audience":"https://sync.example.com","expiresAt":1700000120000}"#)
        rollbackTransport.enqueue(path: "/v2/recovery/session", body: #"{"token":"rec-tok-2","expiresAt":1700000900000,"scope":"recovery"}"#)
        rollbackTransport.enqueue(path: "/v2/recovery/bundle", body: #"{"meta":{"format":"rightpass-vault/1"},"roster":[{"seq":1}],"generation":2,"statements":[]}"#)
        rollbackTransport.enqueue(path: "/v2/recovery/enroll", statusCode: 403, body: #"{"error":{"code":"recovery_consumed"}}"#)

        let failController = VaultRecoveryController(bridge: bridge, transport: rollbackTransport, deviceKeys: rollbackStore)
        _ = try await failController.beginAndFetchBundle(
            account: "acct_rec",
            recoveryCode: "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV",
            serverOrigin: "https://sync.example.com"
        )
        do {
            _ = try await failController.completeEnrollment(
                rootKey: Data(repeating: 0x7a, count: 32),
                rootDevice: "root_1",
                kitGeneration: 2
            )
            XCTFail("expected server rejection")
        } catch {}
        XCTAssertNil(try rollbackStore.loadDeviceState(account: "acct_rec"))
    }

    @MainActor
    func testSyncCoordinatorEnforcesApplyBeforeCheckpointOrderingAndNeverAdvancesOnApplyFailure() async throws {
        let bridge = MockVaultSyncFFIBridge()
        let transport = RecordingVaultHTTPTransport()
        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":0}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            serverOrigin: "https://sync.example.com"
        )

        // Case A: Local apply fails -> confirmApply(appliedOK: false), NO checkpoint POST, snapshot unchanged.
        transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/device/session", body: #"{"token":"sync-tok-1","expiresIn":600}"#)
        transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
        transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
        transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)

        struct ApplyFailure: Error {}
        do {
            _ = try await coordinator.syncPass(account: "acct_sync") { _ in
                throw ApplyFailure()
            }
            XCTFail("expected apply failure")
        } catch is ApplyFailure {}

        XCTAssertEqual(bridge.confirmApplyFlags, [false])
        XCTAssertFalse(transport.requests.contains(where: { $0.method == "POST" && $0.path == "/v2/sync/checkpoints" }))
        XCTAssertEqual(try deviceStore.loadDeviceState(account: "acct_sync")?.syncSnapshotJSON, #"{"applied":0}"#)

        // Case B: Local apply succeeds -> apply runs BEFORE confirmApply(true) BEFORE POST /v2/sync/checkpoints.
        var timeline: [String] = []
        bridge.onConfirmApply = { ok in timeline.append("confirm:\(ok)") }
        transport.onSend = { req in
            if req.method == "POST" && req.path == "/v2/sync/checkpoints" {
                timeline.append("post_checkpoint")
            }
        }
        transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/device/session", body: #"{"token":"sync-tok-2","expiresIn":600}"#)
        transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
        transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
        transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)
        transport.enqueue(path: "/v2/sync/checkpoints", method: "POST", statusCode: 200, body: #"{"ok":true}"#)

        let outcome = try await coordinator.syncPass(account: "acct_sync") { ops in
            XCTAssertEqual(ops.count, 1)
            timeline.append("apply_local")
        }
        XCTAssertEqual(outcome, .synced(appliedOps: 1, pushedOps: 0, appliedSeq: 1, checkpointPosted: true))
        XCTAssertEqual(timeline, ["apply_local", "confirm:true", "post_checkpoint"])
        XCTAssertEqual(try deviceStore.loadDeviceState(account: "acct_sync")?.syncSnapshotJSON, #"{"applied":1}"#)
    }

    @MainActor
    func testSyncCoordinatorRefusesWipeOnUnverified403ButSignsOutOnRustVerifiedRevocation() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([9]).write(to: vaultURL)

        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let lockController = VaultSessionLockController(vaultURL: vaultURL, rootKeys: keys, syncHost: host, identityStore: store, enrolLibrary: FullFakeVaultLibrary())
        _ = await lockController.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(lockController.isUnlocked)

        let bridge = MockVaultSyncFFIBridge()
        let transport = RecordingVaultHTTPTransport()
        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":0}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            sessionLock: lockController,
            serverOrigin: "https://sync.example.com"
        )

        // 1. Unverified HTTP 403 / server_contradicts_roster MUST NOT wipe keys, vault, or sign out.
        bridge.stagePullMode = .serverContradictsRoster
        transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "ef", count: 32))","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/device/session", body: #"{"token":"sync-tok-3","expiresIn":600}"#)
        transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
        transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", statusCode: 403, body: #"{"error":{"code":"device_revoked"}}"#)

        let unverified = try await coordinator.syncPass(account: "acct_sync") { _ in
            XCTFail("must not apply ops on unverified refusal")
        }
        XCTAssertEqual(unverified, .unverifiedRefusal(status: "server_contradicts_roster"))
        XCTAssertTrue(lockController.isUnlocked)
        XCTAssertTrue(keys.exists())
        XCTAssertTrue(FileManager.default.fileExists(atPath: vaultURL.path))
        XCTAssertNotNil(try deviceStore.loadDeviceState(account: "acct_sync"))

        // 2. Rust-verified signed-roster revocation cleanly signs out via VaultSessionLockController and clears device state.
        bridge.stagePullMode = .verifiedRevoked(by: "root_1", rosterSeq: 3)
        transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "ef", count: 32))","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/device/session", body: #"{"token":"sync-tok-4","expiresIn":600}"#)
        transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[{"seq":3,"action":"revoke"}],"more":false}"#)
        transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", statusCode: 410, body: #"{"error":{"code":"device_revoked"}}"#)

        let revoked = try await coordinator.syncPass(account: "acct_sync") { _ in
            XCTFail("must not apply ops when revoked")
        }
        XCTAssertEqual(revoked, .revoked(by: "root_1", rosterSeq: 3))
        XCTAssertEqual(lockController.phase, .revoked)
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(FileManager.default.fileExists(atPath: vaultURL.path))
        XCTAssertNil(try deviceStore.loadDeviceState(account: "acct_sync"))
    }

    @MainActor
    func testSyncCoordinatorSingleFlightSerializesConcurrentPassesWithoutDroppingOutboxEntries() async throws {
        let gate = ReadGate()
        let bridge = MockVaultSyncFFIBridge()
        bridge.trackOutboxInSnapshot = true
        let transport = RecordingVaultHTTPTransport()
        transport.gatePath = "/v2/device/challenge"
        transport.gate = gate

        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":0,"outbox":[]}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            serverOrigin: "https://sync.example.com"
        )

        // Enqueue responses for both passes.
        for tok in ["tok-a", "tok-b"] {
            transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
            transport.enqueue(path: "/v2/device/session", body: #"{"token":"\#(tok)","expiresIn":600}"#)
            transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
            transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", method: "POST", statusCode: 200, body: #"{"ok":true}"#)
        }

        let passA = Task { @MainActor in
            try await coordinator.syncPass(
                account: "acct_sync",
                localWrites: [VaultPendingSyncWrite(collection: "c1", item: "item_A", kind: "put", ciphertext: Data("a".utf8))]
            ) { _ in }
        }
        await gate.reached()

        // Start Pass B concurrently while Pass A is suspended inside transport.send.
        let passB = Task { @MainActor in
            try await coordinator.syncPass(
                account: "acct_sync",
                localWrites: [VaultPendingSyncWrite(collection: "c1", item: "item_B", kind: "put", ciphertext: Data("b".utf8))]
            ) { _ in }
        }
        await Task.yield()

        // Pass B must NOT have opened a sync session while Pass A is still in flight.
        XCTAssertEqual(bridge.openedSnapshots.count, 1)

        // Disable gate for Pass B and release Pass A.
        transport.gate = nil
        await gate.open()

        _ = try await passA.value
        _ = try await passB.value

        // Pass B MUST have opened from Pass A's persisted snapshot (containing item_A), and final
        // persisted snapshot MUST retain BOTH item_A and item_B (zero dropped outbox entries).
        XCTAssertEqual(bridge.openedSnapshots.count, 2)
        XCTAssertTrue(bridge.openedSnapshots[1].contains("item_A"))
        let finalSnapshot = try XCTUnwrap(try deviceStore.loadDeviceState(account: "acct_sync")?.syncSnapshotJSON)
        XCTAssertTrue(finalSnapshot.contains("item_A"))
        XCTAssertTrue(finalSnapshot.contains("item_B"))
    }

    @MainActor
    func testSyncCoordinatorRefusesReplayedLogPageWithoutAdvancingCursorOrWipingKeys() async throws {
        let bridge = MockVaultSyncFFIBridge()
        bridge.stagePullMode = .replayedLogPage
        let transport = RecordingVaultHTTPTransport()
        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":1}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            serverOrigin: "https://sync.example.com"
        )
        transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
        transport.enqueue(path: "/v2/device/session", body: #"{"token":"sync-tok-replay","expiresIn":600}"#)
        transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
        transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
        transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)

        do {
            _ = try await coordinator.syncPass(account: "acct_sync") { _ in
                XCTFail("must not apply ops on replayed log page")
            }
            XCTFail("expected replayed log page failure")
        } catch let error as ProviderError {
            XCTAssertEqual(error, .needsApp(.vaultUnreadable))
        }
        XCTAssertFalse(transport.requests.contains(where: { $0.method == "POST" && $0.path == "/v2/sync/checkpoints" }))
        XCTAssertEqual(try deviceStore.loadDeviceState(account: "acct_sync")?.syncSnapshotJSON, #"{"applied":1}"#)
    }

    @MainActor
    func testSyncCoordinatorSingleFlightCancelsQueuedWaiterWithoutMutatingAndProceedsToNextWaiter() async throws {
        let gate = ReadGate()
        let bridge = MockVaultSyncFFIBridge()
        bridge.trackOutboxInSnapshot = true
        let transport = RecordingVaultHTTPTransport()
        transport.gatePath = "/v2/device/challenge"
        transport.gate = gate

        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":0,"outbox":[]}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            serverOrigin: "https://sync.example.com"
        )

        // Enqueue responses for Task 1 and Task 3 only (Task 2 is cancelled before running).
        for tok in ["tok-1", "tok-3"] {
            transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
            transport.enqueue(path: "/v2/device/session", body: #"{"token":"\#(tok)","expiresIn":600}"#)
            transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
            transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", method: "POST", statusCode: 200, body: #"{"ok":true}"#)
        }

        let task1 = Task { @MainActor in
            try await coordinator.syncPass(
                account: "acct_sync",
                localWrites: [VaultPendingSyncWrite(collection: "c1", item: "item_1", kind: "put", ciphertext: Data("1".utf8))]
            ) { _ in }
        }
        await gate.reached()

        let task2 = Task { @MainActor in
            try await coordinator.syncPass(
                account: "acct_sync",
                localWrites: [VaultPendingSyncWrite(collection: "c1", item: "item_CANCELLED", kind: "put", ciphertext: Data("x".utf8))]
            ) { _ in
                XCTFail("cancelled waiter must not apply ops")
            }
        }
        await Task.yield()

        let task3 = Task { @MainActor in
            try await coordinator.syncPass(
                account: "acct_sync",
                localWrites: [VaultPendingSyncWrite(collection: "c1", item: "item_3", kind: "put", ciphertext: Data("3".utf8))]
            ) { _ in }
        }
        await Task.yield()

        // Cancel Task 2 while Task 1 still holds the single-flight gate.
        task2.cancel()

        // Release Task 1 and disable gate for Task 3.
        transport.gate = nil
        await gate.open()

        _ = try await task1.value
        do {
            _ = try await task2.value
            XCTFail("expected cancelled waiter to throw CancellationError")
        } catch is CancellationError {}
        _ = try await task3.value

        // Task 2 MUST NOT have opened a session, called syncPreparePush, or persisted item_CANCELLED.
        XCTAssertEqual(bridge.openedSnapshots.count, 2)
        XCTAssertEqual(bridge.preparePushCount, 2)
        let finalSnapshot = try XCTUnwrap(try deviceStore.loadDeviceState(account: "acct_sync")?.syncSnapshotJSON)
        XCTAssertTrue(finalSnapshot.contains("item_1"))
        XCTAssertTrue(finalSnapshot.contains("item_3"))
        XCTAssertFalse(finalSnapshot.contains("item_CANCELLED"))
    }

    @MainActor
    func testSyncCoordinatorSingleFlightReleasesGateWhenOwnerThrows() async throws {
        struct TransportBoom: Error {}

        let gate = ReadGate()
        let bridge = MockVaultSyncFFIBridge()
        let transport = RecordingVaultHTTPTransport()
        transport.gatePath = "/v2/device/challenge"
        transport.gate = gate
        transport.throwOnceError = TransportBoom()

        let deviceStore = InMemoryDeviceKeyStore()
        try deviceStore.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_sync",
            deviceID: "dev_1",
            rootDevice: "root_1",
            signSeed: Data(repeating: 0x11, count: 32),
            encSeed: Data(repeating: 0x22, count: 32),
            syncSnapshotJSON: #"{"applied":0}"#
        ))

        let coordinator = VaultSyncCoordinator(
            bridge: bridge,
            transport: transport,
            deviceKeys: deviceStore,
            serverOrigin: "https://sync.example.com"
        )

        // Enqueue replies for queued Pass 2 and subsequent Pass 3.
        for tok in ["tok-queued", "tok-followup"] {
            transport.enqueue(path: "/v2/device/challenge", body: #"{"challenge":"\#(String(repeating: "cd", count: 32))","expiresAt":1700000120000}"#)
            transport.enqueue(path: "/v2/device/session", body: #"{"token":"\#(tok)","expiresIn":600}"#)
            transport.enqueue(path: "/v2/sync/roster?after=2", body: #"{"entries":[],"more":false}"#)
            transport.enqueue(path: "/v2/sync/log?after=0&limit=100&device=dev_1", body: #"{"ops":[],"head_seq":1,"head_link":"00","prev_link":"00","more":false}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", body: #"{"checkpoints":[]}"#)
            transport.enqueue(path: "/v2/sync/checkpoints", method: "POST", statusCode: 200, body: #"{"ok":true}"#)
        }

        let failingOwner = Task { @MainActor in
            try await coordinator.syncPass(account: "acct_sync") { _ in }
        }
        await gate.reached()

        let queuedWaiter = Task { @MainActor in
            try await coordinator.syncPass(account: "acct_sync") { _ in }
        }
        await Task.yield()

        transport.gate = nil
        await gate.open()

        do {
            _ = try await failingOwner.value
            XCTFail("expected transport error from first pass")
        } catch is TransportBoom {}

        // Queued waiter receives the released gate and completes cleanly.
        let queuedOutcome = try await queuedWaiter.value
        XCTAssertEqual(queuedOutcome, .synced(appliedOps: 1, pushedOps: 0, appliedSeq: 1, checkpointPosted: true))

        // Follow-up pass after gate drained also runs without deadlock.
        let followUpOutcome = try await coordinator.syncPass(account: "acct_sync") { _ in }
        XCTAssertEqual(followUpOutcome, .synced(appliedOps: 1, pushedOps: 0, appliedSeq: 1, checkpointPosted: true))
    }

    // MARK: Cloudflare sign-in is Rust's

    @MainActor
    func testCloudflareSignInHandsRustTheAddressAndRecoversWithItsProofAlone() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        let library = FakePhoneVaultLibrary()
        library.accountReplies = [
            #"{"screen":"cf_begun","url":"https://dash.cloudflare.com/oauth2/auth?x=1","pending":"made-up-pending"}"#,
            #"{"screen":"refused","message":"Cloudflare did not grant access"}"#,
            #"{"screen":"cf_proved","proof":"made-up-proof"}"#,
            #"{"screen":"refused","message":"made up"}"#,
        ]
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil, enrolLibrary: FullFakeVaultLibrary())
        let phoneSync = VaultPhoneSync(library: library, vaultURL: vaultURL, session: session,
                                       deviceKeys: InMemoryDeviceKeyStore(), defaults: try ownDefaults())
        let account = VaultPhoneAccount(library: library, vaultURL: vaultURL, phone: phoneSync)

        let signIn = try await account.beginCloudflareSignIn(clientID: "made-up-client",
                                                             redirectURI: "ward://cloudflare")
        XCTAssertEqual(signIn.url.host, "dash.cloudflare.com")
        let landed = try XCTUnwrap(URL(string: "ward://cloudflare?code=c&state=s"))
        do {
            _ = try await account.finishCloudflareSignIn(signIn, callbackURL: landed)
            XCTFail("a refused answer is no proof")
        } catch {}
        let proof = try await account.finishCloudflareSignIn(signIn, callbackURL: landed)
        XCTAssertNil(account.screen)
        await account.recover(proof: proof, recoveryCode: "made-up-code", newPassword: "made up words")
        XCTAssertEqual(account.error, "made up")

        let sent = try library.accountRequests.map {
            try XCTUnwrap(try JSONSerialization.jsonObject(with: $0) as? [String: String])
        }
        XCTAssertEqual(sent.map { $0["op"] }, ["cf_begin", "cf_finish", "cf_finish", "recover"])
        XCTAssertEqual(sent[2]["pending"], "made-up-pending")
        XCTAssertEqual(sent[2]["callback_url"], landed.absoluteString)
        XCTAssertEqual(sent[3]["proof"], "made-up-proof")
    }

    // MARK: Website sign-in is Rust's

    @MainActor
    func testAWebsiteSignInIsGoodForASecondTryOfTheMasterPassword() async throws {
        let library = FakePhoneVaultLibrary()
        library.accountReplies = [
            #"{"screen":"site_begun","url":"https://ward.example.test/sign-in/app?state=s","pending":"made-up-pending"}"#,
            #"{"screen":"refused","message":"not this one"}"#,
            #"{"screen":"signed_in","signed_in":"made-up-account"}"#,
            #"{"screen":"refused","message":"wrong master password"}"#,
            #"{"screen":"refused","message":"wrong master password"}"#,
        ]
        let (account, _) = try makePhoneAccount(library)
        let signIn = try await account.beginSiteSignIn()
        let landed = try XCTUnwrap(URL(string: "https://ward.example.test/signed-in/app?code=c&state=s"))
        do {
            _ = try await account.finishSiteSignIn(signIn, returnedURL: landed)
            XCTFail("a refused answer signs nobody in")
        } catch {}
        let signedIn = try await account.finishSiteSignIn(signIn, returnedURL: landed)
        XCTAssertNil(account.screen, "the browser's half draws nothing")
        await account.openVault(signedIn, masterPassword: "made up words")
        XCTAssertEqual(account.error, "wrong master password")
        await account.openVault(signedIn, masterPassword: "other made up words")
        let sent = try library.accountRequests.map {
            try XCTUnwrap(try JSONSerialization.jsonObject(with: $0) as? [String: String])
        }
        XCTAssertEqual(sent.map { $0["op"] }, ["site_begin", "site_finish", "site_finish", "sign_in", "sign_in"])
        XCTAssertEqual(sent[2]["pending"], "made-up-pending")
        XCTAssertEqual(sent[2]["returned_url"], landed.absoluteString)
        XCTAssertEqual(sent[3]["signed_in"], "made-up-account")
        XCTAssertEqual(sent[4]["signed_in"], "made-up-account")
    }

    @MainActor
    func testAFailedEnrolmentAfterABiometryChangeStillAsksForReEnrolment() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([8]).write(to: vaultURL)
        let keys = MockChooserKeyStore()
        keys.readFailure = .needsApp(.biometricsChanged)
        let library = FullFakeVaultLibrary()
        library.enrolledKey = Data([1])
        let controller = VaultSessionLockController(
            vaultURL: vaultURL, rootKeys: keys, syncHost: nil, enrolLibrary: library)
        let unlocked = await controller.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(controller.phase, .biometricsInvalidated)
        let enrolled = await controller.enrolWithPassphrase(password: "p")
        XCTAssertFalse(enrolled)
        XCTAssertEqual(controller.phase, .biometricsInvalidated)
    }

    @MainActor
    func testAWrongPairingCodeKeepsTheCodeFieldWhileRustSaysThePairingIsOpen() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        let library = FakePhoneVaultLibrary()
        library.joinReplies = [
            #"{"screen":"waiting_offer"}"#,
            #"{"screen":"confirm_code","code":"123456","approver":"dev_made_up"}"#,
            #"{"screen":"refused","code":"verification_required","message":"wrong","open_screen":"confirm_code","pairing_code":"123456"}"#,
            #"{"screen":"refused","code":"caller_refused","message":"pairing was refused"}"#,
        ]
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil, enrolLibrary: FullFakeVaultLibrary())
        let phoneSync = VaultPhoneSync(library: library, vaultURL: vaultURL, session: session,
                                       deviceKeys: InMemoryDeviceKeyStore(), defaults: try ownDefaults())
        let account = VaultPhoneAccount(library: library, vaultURL: vaultURL, phone: phoneSync)

        await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up")
        XCTAssertEqual(account.pairing?.screen, "waiting_offer")
        await account.step()
        await account.step(code: "000000")
        XCTAssertEqual(account.pairing?.screen, "confirm_code")
        XCTAssertEqual(account.pairing?.code, "123456")
        XCTAssertEqual(account.error, "wrong")
        XCTAssertEqual(library.joinsClosed, 0)

        await account.step(code: "000000")
        XCTAssertNil(account.pairing)
        XCTAssertEqual(account.error, "pairing was refused")
        await eventually { library.joinsClosed == 1 }
        XCTAssertEqual(library.joinsClosed, 1)
    }

    @MainActor
    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<2000 where !condition() {
            try? await Task.sleep(nanoseconds: 1_000_000)
        }
    }

    /// Settings of one test alone: a phone set up in another test must not count as set up here.
    private func ownDefaults() throws -> UserDefaults {
        let name = "rightkit.test.phone.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return defaults
    }

    @MainActor
    private func makePhoneAccount(_ library: FakePhoneVaultLibrary) throws
        -> (VaultPhoneAccount, InMemoryDeviceKeyStore) {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil, enrolLibrary: FullFakeVaultLibrary())
        let store = InMemoryDeviceKeyStore()
        let phoneSync = VaultPhoneSync(library: library, vaultURL: vaultURL, session: session, deviceKeys: store,
                                       defaults: try ownDefaults())
        return (VaultPhoneAccount(library: library, vaultURL: vaultURL, phone: phoneSync), store)
    }

    @MainActor
    func testFilesOfACancelledPairingGoOnceTheRequestThatRanMeanwhileEnds() async throws {
        let library = FakePhoneVaultLibrary()
        let key = Data(repeating: 0x33, count: 32).base64EncodedString()
        library.joinReplies = [
            #"{"screen":"waiting_offer"}"#,
            #"{"screen":"done","account_id":"acct_late","worker_origin":"https://w.example.workers.dev","root_key_b64":"\#(key)","sign_seed_b64":"\#(key)","enc_seed_b64":"\#(key)"}"#,
        ]
        library.accountReplies = [#"{"screen":"refused","code":"vault_exists","message":"made up"}"#, #"{"screen":"wiped"}"#]
        let (account, _) = try makePhoneAccount(library)
        await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up")
        let stepGate = DispatchSemaphore(value: 0)
        library.holdNextStep = stepGate
        let step = Task { await account.step() }
        await eventually { library.held }
        account.cancel()

        let signInGate = DispatchSemaphore(value: 0)
        library.holdNextAccount = signInGate
        let signIn = Task { await account.openVault(VaultSignedIn(sealed: "made-up"), masterPassword: "made up words") }
        await eventually { library.accountHeld }
        stepGate.signal()
        await step.value
        XCTAssertEqual(library.accountRequests.count, 1, "nothing is removed while the sign-in runs")
        signInGate.signal()
        await signIn.value
        let request = try XCTUnwrap(library.accountRequests.last)
        let sent = try XCTUnwrap(try JSONSerialization.jsonObject(with: request) as? [String: Any])
        XCTAssertEqual(sent["op"] as? String, "wipe")
        XCTAssertEqual(library.accountRequests.count, 2)
    }

    @MainActor
    func testCancelDuringAStepClosesTheHandleOnceAfterTheStepAndALateDoneAdoptsNothing() async throws {
        let library = FakePhoneVaultLibrary()
        let key = Data(repeating: 0x33, count: 32).base64EncodedString()
        library.joinReplies = [
            #"{"screen":"waiting_offer"}"#,
            #"{"screen":"done","account_id":"acct_late","worker_origin":"https://w.example.workers.dev","root_key_b64":"\#(key)","sign_seed_b64":"\#(key)","enc_seed_b64":"\#(key)"}"#,
        ]
        let (account, store) = try makePhoneAccount(library)
        await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up")

        let gate = DispatchSemaphore(value: 0)
        library.holdNextStep = gate
        let step = Task { await account.step() }
        await eventually { library.held }
        account.cancel()
        XCTAssertFalse(account.busy)
        XCTAssertEqual(library.joinsClosed, 0)

        gate.signal()
        await step.value
        await eventually { library.joinsClosed == 1 }
        XCTAssertEqual(library.joinsClosed, 1)
        XCTAssertNil(account.screen)
        XCTAssertNil(account.pairing)
        XCTAssertNil(account.error)
        XCTAssertNil(try store.loadDeviceState(account: "acct_late"))
        let request = try XCTUnwrap(library.accountRequests.last)
        let sent = try XCTUnwrap(try JSONSerialization.jsonObject(with: request) as? [String: Any])
        XCTAssertEqual(sent["op"] as? String, "wipe")
    }

    @MainActor
    func testAPairingStartedRightAfterCancelIsNotDisturbedByTheOldAnswer() async throws {
        let library = FakePhoneVaultLibrary()
        library.joinReplies = [
            #"{"screen":"waiting_offer"}"#,
            #"{"screen":"refused","code":"caller_refused","message":"old answer"}"#,
            #"{"screen":"waiting_offer"}"#,
        ]
        let (account, _) = try makePhoneAccount(library)
        await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up")

        let gate = DispatchSemaphore(value: 0)
        library.holdNextStep = gate
        let step = Task { await account.step() }
        await eventually { library.held }
        account.cancel()
        await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up-again")
        XCTAssertEqual(account.pairing?.screen, "waiting_offer")

        gate.signal()
        await step.value
        await eventually { library.joinsClosed == 1 }
        XCTAssertEqual(library.closedHandles, [1])
        XCTAssertEqual(account.pairing?.screen, "waiting_offer")
        XCTAssertNil(account.error)
        XCTAssertFalse(account.busy)
    }

    @MainActor
    func testCancelWhileAPairingBeginsLeavesNoHandleAndNoScreen() async throws {
        let library = FakePhoneVaultLibrary()
        library.joinReplies = [#"{"screen":"waiting_offer"}"#]
        let (account, _) = try makePhoneAccount(library)

        let gate = DispatchSemaphore(value: 0)
        library.holdNextBegin = gate
        let pairing = Task {
            await account.pair(VaultSignedIn(sealed: "made-up"), invitation: "made-up")
        }
        await eventually { library.held }
        account.cancel()
        XCTAssertFalse(account.busy)

        gate.signal()
        await pairing.value
        await eventually { library.joinsClosed == 1 }
        XCTAssertEqual(library.joinsClosed, 1)
        XCTAssertNil(account.screen)
        XCTAssertNil(account.pairing)
    }

    // MARK: A6 — Phone Recovery Takeover Codes

    @MainActor
    func testASetUpThatFailsLeavesNothingAndCanBeStartedAgain() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        let keys = MockChooserKeyStore()
        keys.present = false
        let store = InMemoryDeviceKeyStore()
        store.failNextSave = true
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: keys, syncHost: nil, enrolLibrary: FullFakeVaultLibrary())
        let phone = VaultPhoneSync(library: FakePhoneVaultLibrary(), vaultURL: vaultURL, session: session,
                                   deviceKeys: store, defaults: try ownDefaults())
        func adopt(_ account: String) async throws {
            try await phone.adopt(account: account, origin: "https://w.example.workers.dev",
                                  signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                                  rootKey: Data(repeating: 3, count: 32))
        }
        try Data([1]).write(to: vaultURL)
        do {
            try await adopt("acct_made_up")
            XCTFail("device keys that are not kept are no set-up")
        } catch {}
        XCTAssertFalse(phone.isSetUp)
        XCTAssertFalse(keys.exists())
        XCTAssertNil(try store.loadDeviceState(account: "acct_made_up"))
        // Rust installs only where no vault file is.
        XCTAssertFalse(FileManager.default.fileExists(atPath: vaultURL.path))

        try Data([2]).write(to: vaultURL)
        try await adopt("acct_made_up")
        XCTAssertTrue(phone.isSetUp && session.isUnlocked)

        // A phone that is set up keeps what it has.
        do {
            try await adopt("acct_other")
            XCTFail("a second set-up is refused")
        } catch {}
        XCTAssertTrue(phone.isSetUp && session.isUnlocked)
        XCTAssertFalse(keys.exists(), "a set-up stores no root key")
        XCTAssertNotNil(try store.loadDeviceState(account: "acct_made_up"))
        XCTAssertNil(try store.loadDeviceState(account: "acct_other"))
        XCTAssertEqual(try Data(contentsOf: vaultURL), Data([2]))
    }

    /// A Keychain that keeps the old codes must not make every later pass repeat a finished recovery.
    @MainActor
    func testTheCodesOfAFinishedRecoveryAreNeverSentAgain() async throws {
        let vaultURL = try makeTempDir().appendingPathComponent("vault.rkpv")
        try Data([1]).write(to: vaultURL)
        let library = FakePhoneVaultLibrary()
        let store = InMemoryDeviceKeyStore()
        let suiteName = "rightkit.test.phone.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let session = VaultSessionLockController(vaultURL: vaultURL, rootKeys: MockChooserKeyStore(), syncHost: nil, enrolLibrary: FullFakeVaultLibrary())
        func phone() -> VaultPhoneSync {
            VaultPhoneSync(library: library, vaultURL: vaultURL, session: session, deviceKeys: store, defaults: defaults)
        }
        let first = phone()
        try await first.adopt(account: "acct_made_up", origin: "https://w.example.workers.dev",
                              signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                              rootKey: Data(repeating: 3, count: 32),
                              pendingRecovery: VaultPendingRecoveryCodes(oldCode: "RPR1-OLD", newCode: "RPR1-NEW"))
        store.failSnapshots = true
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"recovered":true}"#
        await first.sync()
        let restarted = phone()
        await restarted.sync()
        store.failSnapshots = false
        await restarted.sync()
        let sent = try library.syncRequests.map {
            try XCTUnwrap(try JSONSerialization.jsonObject(with: $0) as? [String: Any])["recovery"] != nil
        }
        XCTAssertEqual(sent, [true, false, false])
        XCTAssertEqual(try store.loadDeviceState(account: "acct_made_up")?.syncSnapshotJSON, "")
    }

    @MainActor
    func testPhoneRecoverySendsOldAndNewCodesToSyncUntilRecoveredTrue() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        try Data([1]).write(to: vaultURL)

        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let baseLibrary = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: baseLibrary, vaultURL: url, rootKey: keyReader)
        }
        let session = VaultSessionLockController(
            vaultURL: vaultURL,
            rootKeys: keys,
            syncHost: host,
            identityStore: store,
            enrolLibrary: baseLibrary
        )
        let phoneLib = FakePhoneVaultLibrary()
        let deviceStore = InMemoryDeviceKeyStore()
        let suiteName = "rightkit.test.phone.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let phoneSync = VaultPhoneSync(
            library: phoneLib,
            vaultURL: vaultURL,
            session: session,
            deviceKeys: deviceStore,
            defaults: defaults
        )
        let account = VaultPhoneAccount(library: phoneLib, vaultURL: vaultURL, phone: phoneSync)

        await account.recover(
            proof: VaultCloudflareProof(sealed: "made-up-proof"),
            recoveryCode: "RPR1-OLD-CODE",
            newPassword: "new master passphrase 42"
        )
        XCTAssertEqual(account.screen?.screen, "done")
        XCTAssertEqual(account.screen?.newRecoveryCode, "RPR1-NEW-CODE")

        // First sync pass must include recovery { old_code, new_code } and hold them while recovered == false.
        phoneLib.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"recovered":false}"#
        await phoneSync.sync(manual: true)
        let firstReq = try XCTUnwrap(phoneLib.syncRequests.last)
        let firstObj = try XCTUnwrap(try JSONSerialization.jsonObject(with: firstReq) as? [String: Any])
        let firstRecovery = try XCTUnwrap(firstObj["recovery"] as? [String: String])
        XCTAssertEqual(firstRecovery["old_code"], "RPR1-OLD-CODE")
        XCTAssertEqual(firstRecovery["new_code"], "RPR1-NEW-CODE")

        // Second sync pass returns recovered == true -> clears pending recovery codes from memory & Keychain.
        phoneLib.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"recovered":true}"#
        await phoneSync.sync(manual: true)
        XCTAssertEqual(phoneLib.syncRequests.count, 2)
        let secondObj = try XCTUnwrap(try JSONSerialization.jsonObject(with: phoneLib.syncRequests[1]) as? [String: Any])
        let secondRecovery = try XCTUnwrap(secondObj["recovery"] as? [String: String])
        XCTAssertEqual(secondRecovery["old_code"], "RPR1-OLD-CODE")
        XCTAssertEqual(secondRecovery["new_code"], "RPR1-NEW-CODE")

        // Third sync pass after recovered == true must NOT send recovery codes again.
        await phoneSync.sync(manual: true)
        XCTAssertEqual(phoneLib.syncRequests.count, 3)
        let thirdObj = try XCTUnwrap(try JSONSerialization.jsonObject(with: phoneLib.syncRequests[2]) as? [String: Any])
        XCTAssertNil(thirdObj["recovery"])

        // A failed pass keeps the last success and says why; so does a restart.
        let synced = try XCTUnwrap(phoneSync.lastSyncedAt)
        phoneLib.nextSyncReply = #"{"code":"auth","message":"no","revoked":false,"blocked_by":"offline","waiting_to_upload":2}"#
        await phoneSync.sync(manual: true)
        XCTAssertEqual(phoneSync.blockedBy, .offline)
        XCTAssertEqual(phoneSync.waitingToUpload, 2)
        XCTAssertEqual(phoneSync.lastSyncedAt, synced)
        let restarted = VaultPhoneSync(library: phoneLib, vaultURL: vaultURL, session: session,
                                       deviceKeys: deviceStore, defaults: defaults)
        XCTAssertEqual(restarted.lastSyncedAt, synced)

        // A pass that broke off may have sent some: no count is better than an old one.
        phoneLib.nextSyncReply = "no answer"
        await phoneSync.sync(manual: true)
        XCTAssertNil(phoneSync.waitingToUpload)
        XCTAssertEqual(phoneSync.lastSyncedAt, synced)
    }

    func testARequestIsClearedInTheBufferThatWasSent() {
        let request = VaultOneUseRequest(Data(repeating: 0x5A, count: 4096))
        let sentFrom = request.use { $0.withUnsafeBytes { UInt(bitPattern: $0.baseAddress) } }
        request.withBytes { left in
            XCTAssertEqual(UInt(bitPattern: left.baseAddress), sentFrom)
            XCTAssertEqual(left.count, 4096)
            XCTAssertTrue(left.allSatisfy { $0 == 0 })
        }
    }

    @MainActor
    func testQuestionsBeforeAVaultChangeNothingOnScreen() async throws {
        let library = FakePhoneVaultLibrary()
        let (account, _) = try makePhoneAccount(library)
        library.accountReplies = [
            #"{"screen":"code_checked","check":"wrong_form"}"#,
            #"{"screen":"strength","score":1,"weak":true,"reasons":[],"master":false}"#,
        ]
        let check = try await account.checkRecoveryCode("made-up")
        XCTAssertEqual(check, .wrongForm)
        let strength = try await account.strength(of: "made-up")
        XCTAssertTrue(strength.weak)
        XCTAssertNil(account.screen)
        XCTAssertNil(account.error)
    }
}

private final class FakePhoneVaultLibrary: PhoneVaultLibrary, @unchecked Sendable {
    var syncRequests: [Data] = []
    var nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"recovered":false}"#

    func checkABI() throws {}
    func open(path: String, key: Data) throws -> Int { 1 }
    func close(_ vault: Int) {}
    /// What the vault lists now; `onSync` is what a pass brings.
    var listing = #"{"identities":[]}"#
    var onSync: (() -> Void)?
    var prepared: [Data] = []
    func identities(_ vault: Int) throws -> Data { Data(listing.utf8) }
    func preparePhoneSync(requestJSON: Data) throws { prepared.append(requestJSON) }
    var drops = 0
    func dropPreparedPhoneSync() { drops += 1 }
    /// What the live line answers, one each; without one it does not tell.
    var liveReplies: [String] = []
    var liveMarks: [String?] = []
    func phoneChange(requestJSON: Data, mark: String?) throws -> () throws -> Data {
        liveMarks.append(mark)
        let reply = Data((liveReplies.isEmpty ? #"{"unserved":true}"# : liveReplies.removeFirst()).utf8)
        return { reply }
    }
    func passwordFill(_ vault: Int, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data { Data() }
    func passkeyAssert(_ vault: Int, rpID: String, clientDataHash: Data, credentialID: Data, userVerified: Bool) throws -> Data { Data() }
    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String, password: String) throws -> Data { Data() }
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String, userVerified: Bool) throws -> Data { Data() }
    func oneTimeCode(_ vault: Int, recordID: String, serviceURL: String) throws -> Data { Data() }
    func loginEntries(_ vault: Int, requestJSON: String) throws -> Data { Data() }
    var accountRequests: [Data] = []
    var accountReplies: [String] = []
    var wipeFails = false
    var unsentOnDisk = false
    var holdNextSync: DispatchSemaphore?
    var syncHeld = false

    func phoneAccount(requestJSON: Data) throws -> Data {
        accountRequests.append(requestJSON)
        let asked = try JSONSerialization.jsonObject(with: requestJSON) as? [String: Any]
        let wiping = ["wipe", "wipe_sent"].contains(asked?["op"] as? String)
        // As Rust does: a refusal is a screen; "wipe_sent" removes nothing while something is unsent.
        if wiping, wipeFails { return Data(#"{"screen":"refused","code":"internal","message":"made up"}"#.utf8) }
        if asked?["op"] as? String == "wipe_sent", unsentOnDisk { return Data(#"{"screen":"unsent"}"#.utf8) }
        if wiping {
            for key in ["vault_path", "state_path"] {
                if let path = asked?[key] as? String { try? FileManager.default.removeItem(atPath: path) }
            }
        }
        if let gate = holdNextAccount {
            holdNextAccount = nil
            accountHeld = true
            gate.wait()
        }
        if !accountReplies.isEmpty { return Data(accountReplies.removeFirst().utf8) }
        if wiping { return Data(#"{"screen":"wiped"}"#.utf8) }
        let root = Data(repeating: 0x33, count: 32).base64EncodedString()
        let sign = Data(repeating: 0x44, count: 32).base64EncodedString()
        let enc = Data(repeating: 0x55, count: 32).base64EncodedString()
        return Data("""
        {"screen":"done","account_id":"acct_phone_rec","worker_origin":"https://w.example.workers.dev","root_key_b64":"\(root)","sign_seed_b64":"\(sign)","enc_seed_b64":"\(enc)","new_recovery_code":"RPR1-NEW-CODE"}
        """.utf8)
    }
    var joinReplies: [String] = []
    var closedHandles: [Int] = []
    var joinsClosed: Int { closedHandles.count }
    private var handles = 0
    /// Set to keep the next call inside the library until signalled; `held` says it got there.
    var holdNextBegin: DispatchSemaphore?
    var holdNextStep: DispatchSemaphore?
    var holdNextAccount: DispatchSemaphore?
    var accountHeld = false
    var held = false
    func joinBegin(requestJSON: Data) throws -> (handle: OpaquePointer?, reply: Data) {
        handles += 1
        let handle = OpaquePointer(bitPattern: handles)
        let reply = Data(joinReplies.removeFirst().utf8)
        if let gate = holdNextBegin {
            holdNextBegin = nil
            held = true
            gate.wait()
        }
        return (handle, reply)
    }
    func joinStep(_ join: OpaquePointer, code: String?) throws -> Data {
        let reply = Data(joinReplies.removeFirst().utf8)
        if let gate = holdNextStep {
            holdNextStep = nil
            held = true
            gate.wait()
        }
        return reply
    }
    func joinClose(_ join: OpaquePointer) { closedHandles.append(Int(bitPattern: join)) }
    func registerPasskey(path: String, key: Data, requestJSON: String, userVerified: Bool) throws -> Data { Data() }
    func queueSignal(vaultPath: String, signalJSON: String) throws {}
    func applySignals(vaultPath: String, key: Data) throws -> Data { Data(#"{"trashed":0}"#.utf8) }
    func unlockHeader(requestJSON: Data) throws -> Data { Data() }
    func installPhoneVault(requestJSON: Data, key: Data) throws {}
    func syncPhoneVault(requestJSON: Data, key: Data) throws -> Data {
        syncRequests.append(requestJSON)
        onSync?()
        if let gate = holdNextSync {
            holdNextSync = nil
            syncHeld = true
            gate.wait()
            // As Rust does at the end of a pass: the sync state is written.
            let asked = try JSONSerialization.jsonObject(with: requestJSON) as? [String: Any]
            if let path = asked?["state_path"] as? String { try Data([9]).write(to: URL(fileURLWithPath: path)) }
        }
        return Data(nextSyncReply.utf8)
    }
}

// MARK: - Sync / Pairing / Recovery Test Fakes

private final class InMemoryDeviceKeyStore: VaultDeviceKeyPersistence, @unchecked Sendable {
    private var states: [String: VaultPersistedDeviceState] = [:]
    var failNextSave = false
    var failSnapshots = false
    var failClear = false

    func saveDeviceState(_ state: VaultPersistedDeviceState) throws {
        if failNextSave {
            failNextSave = false
            throw ProviderError.unavailable
        }
        states[state.account] = state
    }

    private var signing: [String: Data] = [:]
    /// Every read of the whole state, and with it of the seed that opens things.
    private(set) var fullReads = 0
    var refuseFullReads = false

    func loadSigningSeed(account: String) throws -> Data? { signing[account] }
    func saveSigningSeed(account: String, signSeed: Data) throws { signing[account] = signSeed }

    func loadDeviceState(account: String) throws -> VaultPersistedDeviceState? {
        fullReads += 1
        if refuseFullReads { throw ProviderError.unavailable }
        return states[account]
    }

    func updateSyncSnapshot(account: String, snapshotJSON: String) throws {
        if failSnapshots { throw ProviderError.unavailable }
        guard let existing = states[account] else { return }
        states[account] = VaultPersistedDeviceState(
            account: existing.account,
            deviceID: existing.deviceID,
            rootDevice: existing.rootDevice,
            signSeed: existing.signSeed,
            encSeed: existing.encSeed,
            syncSnapshotJSON: snapshotJSON
        )
    }

    func clearDeviceState(account: String) throws {
        if failClear { throw ProviderError.unavailable }
        states.removeValue(forKey: account)
        signing.removeValue(forKey: account)
    }
}

private final class RecordingVaultHTTPTransport: VaultHTTPTransport, @unchecked Sendable {
    private struct QueuedReply {
        let method: String?
        let path: String
        let statusCode: Int
        let body: Data
    }

    private var queue: [QueuedReply] = []
    private(set) var requests: [VaultHTTPRequest] = []
    var onSend: ((VaultHTTPRequest) -> Void)?
    var gatePath: String?
    var gate: ReadGate?
    var throwOnceError: (any Error)?

    func enqueue(path: String, method: String? = nil, statusCode: Int = 200, body: String) {
        queue.append(QueuedReply(method: method, path: path, statusCode: statusCode, body: Data(body.utf8)))
    }

    func send(_ request: VaultHTTPRequest, origin: String) async throws -> VaultHTTPResponse {
        _ = try VaultOriginPolicy.requestURL(origin: origin, path: request.path)
        requests.append(request)
        onSend?(request)
        if let gate, gatePath == request.path {
            await gate.pass()
        }
        if let error = throwOnceError {
            throwOnceError = nil
            throw error
        }
        if let idx = queue.firstIndex(where: { $0.path == request.path && ($0.method == nil || $0.method == request.method) }) {
            let matched = queue.remove(at: idx)
            return VaultHTTPResponse(statusCode: matched.statusCode, body: matched.body)
        }
        return VaultHTTPResponse(statusCode: 200, body: Data(#"{"ok":true}"#.utf8))
    }
}

private final class MockVaultSyncFFIBridge: VaultSyncFFIBridge, @unchecked Sendable {
    enum StagePullMode {
        case ok
        case serverContradictsRoster
        case verifiedRevoked(by: String, rosterSeq: UInt64)
        case replayedLogPage
    }

    var expectedPairingCode = "654321"
    var confirmCodeFailureStatus: Int32 = 12
    var stagePullMode: StagePullMode = .ok
    var trackOutboxInSnapshot = false
    var confirmedCodes: [String] = []
    var confirmApplyFlags: [Bool] = []
    var closedPairingHandles: [UInt] = []
    var closedRecoveryHandles: [UInt] = []
    var openedSnapshots: [String] = []
    var preparePushCount = 0
    private var finishedBundleByHandle: [UInt: Data] = [:]
    private var currentOutbox: [String] = []
    var lastRecoveryChallengeJSON: Data?
    var onConfirmApply: ((Bool) -> Void)?

    func checkABI() throws {}

    func pairJoinBegin(requestJSON: Data) throws -> (handle: VaultPairingHandle, responseJSON: Data) {
        let reply = """
        {"account":"acct_pair","slot":"00112233445566778899aabbccddeeff","invitation_secret":"ffeeddccbbaa99887766554433221100","device_id":"dev_new_1","request":{"account":"acct_pair","signKey":"aa","encKey":"bb","commit":"cc"},"relay_message":{"from":"new","kind":"request","body":"{}"}}
        """
        return (VaultPairingHandle(rawValue: 1), Data(reply.utf8))
    }

    func pairJoinClose(_ handle: VaultPairingHandle) {
        closedPairingHandles.append(handle.rawValue)
    }

    func pairJoinReceiveOffer(_ handle: VaultPairingHandle, offerJSON: Data) throws -> Data {
        Data("""
        {"reveal":{"nonceNew":"00112233445566778899aabbccddeeff"},"relay_message":{"from":"new","kind":"reveal","body":"{}"},"pairing_code":"\(expectedPairingCode)","approver":"root_1","root_device":"root_1"}
        """.utf8)
    }

    func pairJoinConfirmCode(_ handle: VaultPairingHandle, code: String) throws -> Data {
        confirmedCodes.append(code)
        guard code == expectedPairingCode else {
            throw VaultCopyStatus.providerError(confirmCodeFailureStatus)
        }
        return Data(#"{"confirmed":true,"root_device":"root_1"}"#.utf8)
    }

    func pairJoinCountersign(_ handle: VaultPairingHandle, draftJSON: Data) throws -> Data {
        Data(#"{"signature_hex":"aa","relay_message":{"from":"new","kind":"countersignature","body":"aa"}}"#.utf8)
    }

    func pairJoinFinish(_ handle: VaultPairingHandle, bundleJSON: Data) throws -> Data {
        if let previous = finishedBundleByHandle[handle.rawValue] {
            guard previous == bundleJSON else {
                throw VaultCopyStatus.providerError(2)
            }
        } else {
            finishedBundleByHandle[handle.rawValue] = bundleJSON
        }
        let rootB64 = Data(repeating: 0x42, count: 32).base64EncodedString()
        let signB64 = Data(repeating: 0x51, count: 32).base64EncodedString()
        let encB64 = Data(repeating: 0x52, count: 32).base64EncodedString()
        return Data("""
        {"account":"acct_pair","device_id":"dev_new_1","root_device":"root_1","roster_seq":2,"roster_hash":"aa","generation":1,"root_key_b64":"\(rootB64)","device_sign_seed_b64":"\(signB64)","device_enc_seed_b64":"\(encB64)","header_json":{"format":"rightpass-vault/1"},"sync_snapshot_json":"{\\"applied\\":0}"}
        """.utf8)
    }

    func recoveryBegin(requestJSON: Data) throws -> (handle: VaultRecoveryHandle, responseJSON: Data) {
        let reply = """
        {"account":"acct_rec","device_id":"dev_rec_1","lookup":"\(String(repeating: "11", count: 32))","verifier":"\(String(repeating: "22", count: 32))","challenge_request":{"account":"acct_rec","lookup":"\(String(repeating: "11", count: 32))"}}
        """
        return (VaultRecoveryHandle(rawValue: 2), Data(reply.utf8))
    }

    func recoveryClose(_ handle: VaultRecoveryHandle) {
        closedRecoveryHandles.append(handle.rawValue)
    }

    func recoverySignProof(_ handle: VaultRecoveryHandle, challengeJSON: Data) throws -> Data {
        lastRecoveryChallengeJSON = challengeJSON
        return Data("""
        {"signature":"\(String(repeating: "33", count: 64))","session_request":{"account":"acct_rec","lookup":"\(String(repeating: "11", count: 32))","challenge":"\(String(repeating: "ab", count: 32))","signature":"\(String(repeating: "33", count: 64))"}}
        """.utf8)
    }

    func recoveryPrepareEnroll(_ handle: VaultRecoveryHandle, rootKey: Data, bundleJSON: Data) throws -> Data {
        let signB64 = Data(repeating: 0x61, count: 32).base64EncodedString()
        let encB64 = Data(repeating: 0x62, count: 32).base64EncodedString()
        return Data("""
        {"account":"acct_rec","device_id":"dev_rec_1","root_device":"root_1","generation":3,"roster_seq":3,"roster_hash":"aa","enroll_request":{"entry":{"seq":3,"action":"enroll"},"statement":{"v":1,"generation":3,"device":"dev_rec_1"},"newVerifier":"\(String(repeating: "44", count: 32))"},"new_recovery_code":"RPR1-NEWW-CODE-0000-1111-2222-3333-4444","device_sign_seed_b64":"\(signB64)","device_enc_seed_b64":"\(encB64)","meta":{},"statements":[],"sync_snapshot_json":"{\\"applied\\":0}"}
        """.utf8)
    }

    func syncSessionOpen(account: String, rootDevice: String?, signSeed: Data, encSeed: Data, snapshotJSON: String?) throws -> VaultSyncHandle {
        if let snapshotJSON {
            openedSnapshots.append(snapshotJSON)
            if trackOutboxInSnapshot,
               let data = snapshotJSON.data(using: .utf8),
               let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               let outbox = obj["outbox"] as? [String] {
                currentOutbox = outbox
            }
        }
        return VaultSyncHandle(rawValue: 3)
    }

    func syncSessionClose(_ handle: VaultSyncHandle) {}

    func syncSessionSnapshot(_ handle: VaultSyncHandle) throws -> Data {
        Data(#"{"account":"acct_sync","device_id":"dev_1","root_device":"root_1","roster_seq":2,"applied_seq":0,"is_member":true,"self_revoked":false,"snapshot":{"applied":0}}"#.utf8)
    }

    func syncSignSessionChallenge(_ handle: VaultSyncHandle, challengeJSON: Data) throws -> Data {
        Data(#"{"account":"acct_sync","device":"dev_1","challenge":"cd","signature":"ef"}"#.utf8)
    }

    func syncPullRequest(_ handle: VaultSyncHandle, limit: Int) throws -> Data {
        Data(#"{"roster_path":"/v2/sync/roster?after=2","log_path":"/v2/sync/log?after=0&limit=100&device=dev_1","checkpoints_path":"/v2/sync/checkpoints","challenge_request":{"account":"acct_sync","device":"dev_1"},"roster_after":2,"log_after":0,"device_id":"dev_1"}"#.utf8)
    }

    func syncStagePull(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data {
        switch stagePullMode {
        case .ok:
            let ct = Data("sealed-item".utf8).base64EncodedString()
            return Data("""
            {"status":"ok","verified_revoked":false,"roster_entries_applied":0,"applied_seq":0,"next_cursor":1,"more":false,"ops":[{"server_seq":1,"op_id":"op_1","account":"acct_sync","device":"root_1","counter":1,"collection":"c1","item":"item_1","revision":"rev_1","parents":[],"kind":"put","key_epoch":1,"roster_seq":2,"ciphertext_hash":"aa","ciphertext_b64":"\(ct)"}],"refused_ops":[],"conflicts":[],"checkpoint_ready":true}
            """.utf8)
        case .serverContradictsRoster:
            return Data(#"{"status":"server_contradicts_roster","verified_revoked":false,"applied_seq":0,"next_cursor":0,"more":false,"ops":[],"refused_ops":[],"conflicts":[],"checkpoint_ready":false}"#.utf8)
        case .verifiedRevoked(let by, let seq):
            return Data("""
            {"status":"revoked","verified_revoked":true,"revoked_by":"\(by)","revoked_roster_seq":\(seq),"applied_seq":0,"next_cursor":0,"more":false,"ops":[],"refused_ops":[],"conflicts":[],"checkpoint_ready":false}
            """.utf8)
        case .replayedLogPage:
            throw VaultCopyStatus.providerError(5)
        }
    }

    func syncConfirmApply(_ handle: VaultSyncHandle, appliedOK: Bool) throws -> Data {
        confirmApplyFlags.append(appliedOK)
        onConfirmApply?(appliedOK)
        if appliedOK {
            if trackOutboxInSnapshot {
                let outboxJSON = (try? String(data: JSONSerialization.data(withJSONObject: currentOutbox), encoding: .utf8)) ?? "[]"
                return Data("""
                {"committed":true,"applied_seq":1,"roster_seq":2,"checkpoint_request":{"checkpoint":{"server_seq":1}},"snapshot":{"applied":1,"outbox":\(outboxJSON)}}
                """.utf8)
            }
            return Data(#"{"committed":true,"applied_seq":1,"roster_seq":2,"checkpoint_request":{"checkpoint":{"server_seq":1}},"snapshot":{"applied":1}}"#.utf8)
        }
        return Data(#"{"committed":false,"applied_seq":0,"roster_seq":2,"checkpoint_request":null,"snapshot":{"applied":0}}"#.utf8)
    }

    func syncPreparePush(_ handle: VaultSyncHandle, requestJSON: Data) throws -> Data {
        preparePushCount += 1
        if trackOutboxInSnapshot,
           let obj = try? JSONSerialization.jsonObject(with: requestJSON) as? [String: Any],
           let writes = obj["writes"] as? [[String: Any]] {
            for write in writes {
                if let item = write["item"] as? String {
                    currentOutbox.append(item)
                }
            }
            let outboxJSON = (try? String(data: JSONSerialization.data(withJSONObject: currentOutbox), encoding: .utf8)) ?? "[]"
            return Data("""
            {"push_path":"/v2/sync/log/push","batches":[],"receipts":[],"pending_count":\(currentOutbox.count),"snapshot":{"applied":1,"outbox":\(outboxJSON)}}
            """.utf8)
        }
        return Data(#"{"push_path":"/v2/sync/log/push","batches":[],"receipts":[],"pending_count":0,"snapshot":{"applied":1}}"#.utf8)
    }

    func syncApplyPushResponse(_ handle: VaultSyncHandle, responseJSON: Data) throws -> Data {
        Data(#"{"status":"ok","verified_revoked":false,"accepted":0,"duplicates":0,"conflicts":0,"rejected":[],"needs_repull":false}"#.utf8)
    }
}

private struct FakeVerifier: UserVerifier {
    var failure: ProviderError?
    var gate: ReadGate?
    var calls: CallCounter?
    func verify(reason: String) async throws {
        calls?.add()
        if let gate { await gate.pass() }
        if let failure { throw failure }
    }
}

#if os(macOS)
@available(macOS 14.0, *)
private final class PasswordController: VaultProviderController {
    var submit: ((String) -> Void)?
    override func loadView() { view = NSView(frame: NSRect(x: 0, y: 0, width: 100, height: 100)) }
    override func presentMasterPassword(wrongPassword: Bool, onSubmit: @escaping (String) -> Void,
                                        onCancel: @escaping () -> Void) {
        submit = onSubmit
    }
}
#endif

// MARK: - The stored key is opt-in

@available(iOS 17.0, macOS 14.0, *)
@MainActor
final class DeviceUnlockTests: XCTestCase {
    private let library = FullFakeVaultLibrary()
    private let keys: MockChooserKeyStore = {
        let keys = MockChooserKeyStore()
        keys.present = false
        keys.indexPresent = false
        return keys
    }()
    private let store = RecordingIdentityStore()
    private let key = Data(repeating: 0x33, count: 32)

    private func vault(memoryKiB: Int = 65_536) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("vault.rkpv")
        try Data(#"{"kdf":{"memory_kib":\#(memoryKiB)}}"#.utf8).write(to: url)
        return url
    }

    private func controller(_ url: URL, verifier: FakeVerifier = FakeVerifier()) -> VaultSessionLockController {
        let library = self.library
        let host = ProviderSyncHost(vaultURL: url, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        return VaultSessionLockController(vaultURL: url, rootKeys: keys, syncHost: host, identityStore: store,
                                          enrolLibrary: library, verifier: verifier)
    }

    private func opened(_ url: URL, verifier: FakeVerifier = FakeVerifier()) async -> VaultSessionLockController {
        let session = controller(url, verifier: verifier)
        let open = await session.enrolWithPassphrase(password: "p")
        XCTAssertTrue(open)
        return session
    }

    func testAdoptingAndThePasswordStoreNothing() async throws {
        let url = try vault()
        let session = await opened(url)
        try await session.adoptInstalledVault(rootKey: key)
        try await session.adoptEnrolledVault(sealedVault: try Data(contentsOf: url), rootKey: key)
        XCTAssertTrue(session.isUnlocked)
        XCTAssertFalse(session.deviceUnlockIsOn)
        XCTAssertFalse(keys.exists())
        let replaces = await store.replaces.count
        XCTAssertGreaterThan(replaces, 0, "identities are offered with the key in memory only")
    }

    func testARestartWithItOffShowsLocked() async throws {
        let session = controller(try vault())
        XCTAssertEqual(session.phase, .locked)
        session.refreshEnrollmentState()
        XCTAssertEqual(session.phase, .locked)
        let unlocked = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(session.phase, .locked)
        XCTAssertEqual(keys.readReasons, [])
    }

    func testTurningOnIsRefusedWhileLockedAndWhenThePersonCancels() async throws {
        let url = try vault()
        let locked = controller(url)
        do {
            try await locked.turnOnDeviceUnlock(reason: "On")
            XCTFail("locked")
        } catch {
            XCTAssertEqual(error as? ProviderError, .failed("unlock the vault first"))
        }
        let session = await opened(url, verifier: FakeVerifier(failure: .userCancelled))
        do {
            try await session.turnOnDeviceUnlock(reason: "On")
            XCTFail("cancelled")
        } catch {
            XCTAssertEqual(error as? ProviderError, .userCancelled)
        }
        XCTAssertFalse(keys.exists())
        XCTAssertTrue(session.isUnlocked)
    }

    func testALockBetweenVerifyingAndStoringStoresNothing() async throws {
        let gate = ReadGate()
        let session = await opened(try vault(), verifier: FakeVerifier(gate: gate))
        let turningOn = Task { try await session.turnOnDeviceUnlock(reason: "On") }
        await gate.reached()
        await session.lock()
        await gate.open()
        do {
            try await turningOn.value
            XCTFail("the vault locked")
        } catch {
            XCTAssertEqual(error as? ProviderError, .failed("the vault locked first"))
        }
        XCTAssertFalse(keys.exists())
    }

    func testNoUnlockGoesThroughWhileThePersonIsVerified() async throws {
        let gate = ReadGate()
        let session = await opened(try vault(), verifier: FakeVerifier(gate: gate))
        let turningOn = Task { try await session.turnOnDeviceUnlock(reason: "On") }
        await gate.reached()
        await session.lock()
        let tried = library.calls.filter { $0 == "enrol" }.count
        let again = await session.enrolWithPassphrase(password: "p")
        XCTAssertFalse(again)
        XCTAssertEqual(library.calls.filter { $0 == "enrol" }.count, tried)
        await gate.open()
        do {
            try await turningOn.value
            XCTFail("the vault locked")
        } catch {
            XCTAssertEqual(error as? ProviderError, .failed("the vault locked first"))
        }
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(session.isUnlocked)
    }

    func testAKeyThatCannotBeStoredLeavesItOff() async throws {
        let session = await opened(try vault())
        keys.storeFailure = .unavailable
        do {
            try await session.turnOnDeviceUnlock(reason: "On")
            XCTFail("not stored")
        } catch {
            XCTAssertEqual(error as? ProviderError, .unavailable)
        }
        XCTAssertFalse(session.deviceUnlockIsOn)
    }

    func testOffRemovesBothKeysAndKeepsTheSessionAndTheIdentities() async throws {
        let session = await opened(try vault())
        try await session.turnOnDeviceUnlock(reason: "On")
        XCTAssertTrue(session.deviceUnlockIsOn)
        XCTAssertEqual(keys.storedKey, key)
        keys.indexPresent = true
        try await session.turnOffDeviceUnlock()
        XCTAssertFalse(session.deviceUnlockIsOn)
        XCTAssertFalse(keys.indexKeyExists())
        XCTAssertTrue(session.isUnlocked)
        let clears = await store.clears
        XCTAssertEqual(clears, 0)
    }

    func testAStoredKeyThatCannotBeReplacedIsRemoved() async throws {
        let session = await opened(try vault())
        try await session.turnOnDeviceUnlock(reason: "On")
        keys.storeFailure = .unavailable
        try await session.adoptInstalledVault(rootKey: Data(repeating: 0x44, count: 32))
        XCTAssertFalse(session.deviceUnlockIsOn)
        XCTAssertTrue(session.isUnlocked)
    }

    func testTheAppSavesWithTheKeyOfTheSession() async throws {
        let url = try vault()
        let session = await opened(url)
        let writer = VaultWriter(library: library, vaultURL: url, rootKeys: keys)
        let browser = VaultBrowserViewModel(library: library, vaultURL: url, session: session, writer: writer)
        let id = try await browser.saveNewLogin(VaultLoginDraft(title: "Example", username: "alice", password: "made up",
                                                               origin: "https://example.com"))
        XCTAssertEqual(id, "login_2")
        XCTAssertEqual(keys.readReasons, [])
    }

    // MARK: AutoFill asks for the master password

    private final class Sheet {
        var asks: [Bool] = []
        var submit: ((String) -> Void)?
        var cancel: (() -> Void)?
        var cancels = 0
        var failures: [ProviderError] = []
        var answers: [String] = []
        var used: CredentialBackend?
    }

    private func makeRequests(_ sheet: Sheet) -> ProviderRequests {
        ProviderRequests(
            askPassword: { wrong, submit, cancel in
                sheet.asks.append(wrong)
                sheet.submit = submit
                sheet.cancel = cancel
            },
            cancelled: { sheet.cancels += 1 },
            failed: { error, _ in sheet.failures.append(error as? ProviderError ?? .unavailable) })
    }

    private func copyBackend(_ url: URL) -> VaultCopyBackend<FullFakeVaultLibrary> {
        library.rightPassword = "right"
        return VaultCopyBackend(library: library, vaultURL: url, rootKeys: keys)
    }

    private let asked = PasswordFillRequest(recordID: "login_1", serviceURL: "https://github.com", expectedUser: nil)

    private func fill(_ sheet: Sheet, completes: Bool = false) -> ProviderRequests.Work {
        let asked = self.asked
        return { backend in
            sheet.used = backend
            sheet.answers.append(try await backend.fillPassword(asked).password)
            return completes ? {} : nil
        }
    }

    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<2000 where !condition() {
            try? await Task.sleep(nanoseconds: 1_000_000)
        }
        XCTAssertTrue(condition())
    }

    private func expectWiped(_ backend: CredentialBackend?) async {
        do {
            _ = try await backend?.fillPassword(asked)
            XCTFail("the key must be gone")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.deviceUnlockOff))
        }
    }

    func testAReplacedRequestApprovedLateWritesAndAnswersNothing() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        library.rightPassword = "right"
        let backend = VaultCopyBackend(library: library, vaultURL: try vault(), rootKeys: keys, writes: true)
        let gate = ReadGate()
        keys.present = true
        keys.readGate = gate
        let save = PasswordSaveRequest(serviceURL: "https://example.com", title: "", user: "person",
                                       password: "made up words")
        let work: ProviderRequests.Work = { backend in
            sheet.answers.append(try await backend.savePassword(save))
            return nil
        }
        requests.run(backend, stale: nil, work)
        await gate.reached()
        requests.end()
        await gate.open()
        await settle()
        XCTAssertFalse(library.calls.contains("saveLogin"))
        XCTAssertEqual(sheet.answers, [])
        XCTAssertEqual(sheet.failures, [])

        keys.readGate = nil
        requests.run(backend, stale: nil, work)
        await eventually { sheet.answers == ["login_2"] }
        XCTAssertEqual(library.calls.filter { $0 == "saveLogin" }.count, 1)
    }

    func testARequestAsksIsAnsweredAndTheNextAsksAgain() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        let backend = copyBackend(try vault())
        requests.run(backend, stale: nil, fill(sheet, completes: true))
        await eventually { sheet.asks == [false] }
        sheet.submit?("right")
        await eventually { sheet.answers == ["synthetic-password"] }
        XCTAssertFalse(keys.exists())
        await expectWiped(sheet.used)
        requests.run(backend, stale: nil, fill(sheet))
        await eventually { sheet.asks == [false, false] }
    }

    func testOnePasswordServesTheListAndTheFillAndCancelWipes() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        let backend = copyBackend(try vault())
        requests.run(backend, stale: nil, fill(sheet))
        await eventually { sheet.asks.count == 1 }
        sheet.submit?("right")
        await eventually { sheet.answers.count == 1 }
        for _ in 0..<20 { await Task.yield() }
        requests.run(backend, stale: nil, fill(sheet))
        await eventually { sheet.answers.count == 2 }
        XCTAssertEqual(sheet.asks.count, 1)
        requests.end()
        await expectWiped(sheet.used)
    }

    func testAWrongPasswordAnswersNothingAndACancelEndsIt() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.run(copyBackend(try vault()), stale: nil, fill(sheet))
        await eventually { sheet.asks == [false] }
        sheet.submit?("wrong")
        await eventually { sheet.asks == [false, true] }
        XCTAssertEqual(sheet.answers, [])
        XCTAssertFalse(keys.exists())
        sheet.cancel?()
        XCTAssertEqual(sheet.cancels, 1)
        sheet.submit?("right")
        await settle()
        XCTAssertEqual(sheet.answers, [])
    }

    func testAHeaderAboveTheLimitIsNotDerived() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        let backend = copyBackend(try vault(memoryKiB: 131_072))
        requests.run(backend, stale: nil, fill(sheet))
        await eventually { sheet.failures == [.needsApp(.passwordNeedsApp)] }
        XCTAssertEqual(sheet.asks, [])
        XCTAssertThrowsError(try backend.session(password: "right"))
        XCTAssertEqual(library.calls, [])
    }

    private func answered(_ sheet: Sheet, _ requests: ProviderRequests, _ url: URL) async {
        requests.run(copyBackend(url), stale: nil, fill(sheet))
        await eventually { sheet.asks.count == 1 }
        sheet.submit?("right")
        await eventually { sheet.answers.count == 1 }
        for _ in 0..<20 { await Task.yield() }
    }

    func testAFailureAfterThePasswordEndsTheSession() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        await answered(sheet, requests, try vault())
        requests.run(copyBackend(try vault()), stale: nil) { _ in throw ProviderError.unavailable }
        await eventually { sheet.failures.count == 1 }
        await expectWiped(sheet.used)
    }

    func testAnIdleSheetLosesTheKey() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.idleSeconds = 0.05
        await answered(sheet, requests, try vault())
        try await Task.sleep(nanoseconds: 300_000_000)
        await expectWiped(sheet.used)
    }

    func testAVaultThatCannotBeReadSendsThePersonToTheAppAtOnce() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.run(copyBackend(try vault()), stale: nil) { _ in throw VaultCopyStatus.providerError(5) }
        await eventually { sheet.failures == [.needsApp(.vaultUnreadable)] }
        XCTAssertEqual(sheet.asks, [], "no password is asked for")
    }

    /// Runs a request that waits at a gate, ends it there, and lets it go on.
    private func endedWhileWorking(_ finish: @escaping @MainActor (Sheet) throws -> ProviderRequests.Completion?) async throws -> Sheet {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        let gate = ReadGate()
        var worked = false
        requests.run(copyBackend(try vault()), stale: nil) { _ in
            await gate.pass()
            worked = true
            return try finish(sheet)
        }
        await gate.reached()
        requests.end()
        await gate.open()
        await eventually { worked }
        await settle()
        return sheet
    }

    func testARequestEndedWhileItWorksIsNotAnswered() async throws {
        let sheet = try await endedWhileWorking { sheet in { sheet.answers.append("late") } }
        XCTAssertEqual(sheet.answers, [])
    }

    func testARequestEndedWhileItWorksReportsNoFailure() async throws {
        let sheet = try await endedWhileWorking { _ in throw ProviderError.unavailable }
        XCTAssertEqual(sheet.failures, [])
    }

    func testTheUnusedTimeDoesNotEndARequestAtWork() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.idleSeconds = 0.05
        await answered(sheet, requests, try vault())
        let gate = ReadGate()
        requests.run(copyBackend(try vault()), stale: nil) { _ in
            await gate.pass()
            return { sheet.answers.append("done") }
        }
        await gate.reached()
        try await Task.sleep(nanoseconds: 200_000_000)
        await gate.open()
        await eventually { sheet.answers.last == "done" }
    }

    func testTheFifthWrongPasswordSendsThePersonToTheApp() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.run(copyBackend(try vault()), stale: nil, fill(sheet))
        for attempt in 1...4 {
            await eventually { sheet.asks.count == attempt }
            sheet.submit?("wrong")
        }
        await eventually { sheet.asks.count == 5 }
        sheet.submit?("wrong")
        await eventually { sheet.failures == [.needsApp(.tooManyWrongPasswords)] }
        XCTAssertEqual(sheet.asks.count, 5)
        sheet.submit?("right")
        await settle()
        XCTAssertEqual(sheet.answers, [], "the last password field takes nothing more")
        requests.run(copyBackend(try vault()), stale: nil, fill(sheet))
        await eventually { sheet.failures.count == 2 }
        XCTAssertEqual(sheet.asks.count, 5, "the same sheet does not ask again")
    }

    #if os(macOS)
    private func sheetController(_ url: URL) async -> (PasswordController, Sheet) {
        let sheet = Sheet()
        let controller = PasswordController(nibName: nil, bundle: nil)
        controller.cancelSystemRequest = { _ in sheet.cancels += 1 }
        controller.requests.run(copyBackend(url), stale: nil, fill(sheet))
        await eventually { controller.submit != nil }
        controller.submit?("right")
        await eventually { sheet.answers.count == 1 }
        for _ in 0..<20 { await Task.yield() }
        return (controller, sheet)
    }

    func testADismissedSheetKeepsNoKey() async throws {
        let (controller, sheet) = await sheetController(try vault())
        controller.viewDidDisappear()
        await expectWiped(sheet.used)
    }

    func testACancelledRequestKeepsNoKey() async throws {
        let (controller, sheet) = await sheetController(try vault())
        controller.cancel(.userCanceled)
        XCTAssertEqual(sheet.cancels, 1)
        await expectWiped(sheet.used)
    }
    #endif

    // MARK: A key nobody owns

    private func turnedOnBefore() {
        keys.present = true
        keys.indexPresent = true
    }

    func testAKeyLeftByADeletedAppIsRemovedAtStart() async throws {
        turnedOnBefore()
        let url = try vault()
        try FileManager.default.removeItem(at: url)
        _ = controller(url)
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(keys.indexKeyExists())
    }

    func testASetUpDoesNotTakeAKeyThatWasThereBefore() async throws {
        turnedOnBefore()
        let url = try vault()
        let session = controller(url)
        let name = "rightkit.test.phone.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        let phone = VaultPhoneSync(library: FakePhoneVaultLibrary(), vaultURL: url, session: session,
                                   deviceKeys: InMemoryDeviceKeyStore(), defaults: defaults)
        try await phone.adopt(account: "acct_made_up", origin: "https://w.example.workers.dev",
                              signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                              rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(keys.exists())
    }

    func testAnotherAccountsVaultDoesNotTakeTheStoredKey() async throws {
        let url = try vault()
        turnedOnBefore()
        let session = await opened(url)
        let stored = keys.storeCount
        try await session.adoptEnrolledVault(sealedVault: Data(#"{"account":"other"}"#.utf8), rootKey: key)
        XCTAssertEqual(keys.storeCount, stored)
        XCTAssertFalse(session.deviceUnlockIsOn)
    }

    func testAKeyThatCannotBeRemovedReadsAsOff() async throws {
        turnedOnBefore()
        keys.removeFails = true
        let url = try vault()
        try FileManager.default.removeItem(at: url)
        let session = controller(url)
        try Data(#"{"kdf":{"memory_kib":65536}}"#.utf8).write(to: url)
        XCTAssertTrue(keys.exists())
        XCTAssertFalse(session.deviceUnlockIsOn)
        try await session.adoptInstalledVault(rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testALeftOverIndexKeyIsRemovedAtStartAndGoesFirst() async throws {
        keys.indexPresent = true
        let session = controller(try vault())
        XCTAssertFalse(keys.indexKeyExists())
        keys.removals = []
        try await session.turnOffDeviceUnlock()
        XCTAssertEqual(keys.removals, ["index", "root"])
    }

    func testAnEarlierKeyIsClearedOnce() async throws {
        turnedOnBefore()
        let session = controller(try vault())
        let name = "rightkit.test.once.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        XCTAssertTrue(session.deviceUnlockIsOn)
        try await session.turnOffDeviceUnlockOnce(defaults: defaults)
        XCTAssertFalse(session.deviceUnlockIsOn)
        turnedOnBefore()
        try await session.turnOffDeviceUnlockOnce(defaults: defaults)
        XCTAssertTrue(session.deviceUnlockIsOn)
    }

    func testTurningOffDuringAnAdoptAfterAFaceChangeHolds() async throws {
        let gate = ReadGate()
        let store = RecordingIdentityStore(replaceGate: gate)
        let url = try vault()
        turnedOnBefore()
        keys.readFailure = .needsApp(.biometricsChanged)
        let library = self.library
        let host = ProviderSyncHost(vaultURL: url, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        let session = VaultSessionLockController(vaultURL: url, rootKeys: keys, syncHost: host, identityStore: store,
                                                 enrolLibrary: library)
        _ = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertEqual(session.phase, .biometricsInvalidated)
        keys.present = false
        let sealed = try Data(contentsOf: url)
        let adopting = Task { try await session.adoptEnrolledVault(sealedVault: sealed, rootKey: Data(repeating: 0x33, count: 32)) }
        await gate.reached()
        let turningOff = Task { try await session.turnOffDeviceUnlock() }
        for _ in 0..<20 { await Task.yield() }
        await gate.open()
        try await adopting.value
        try await turningOff.value
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(session.deviceUnlockIsOn)
    }

    func testATypedKeyGoesAfterTwoMinutesWithoutUse() async throws {
        final class Clock: @unchecked Sendable { var now = Date(timeIntervalSince1970: 0) }
        let clock = Clock()
        let held = RequestKey(key, now: { clock.now })
        clock.now += 119
        _ = try await held.read(reason: "")
        clock.now += 119
        XCTAssertTrue(held.exists())
        clock.now += 1
        XCTAssertFalse(held.exists())
    }

    func testATypedKeyIsNotReadWhenIdleAndIsNeverStored() async throws {
        final class Clock: @unchecked Sendable { var now = Date(timeIntervalSince1970: 0) }
        let clock = Clock()
        let held = RequestKey(key, now: { clock.now })
        XCTAssertThrowsError(try held.store(key))
        clock.now += 120
        do {
            _ = try await held.read(reason: "")
            XCTFail("idle too long")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.deviceUnlockOff))
        }
    }

    func testASheetDismissedWhileThePasswordIsWorkedOnAnswersNothing() async throws {
        let sheet = Sheet()
        let requests = makeRequests(sheet)
        requests.run(copyBackend(try vault()), stale: nil, fill(sheet))
        await eventually { sheet.asks.count == 1 }
        sheet.submit?("right")
        requests.end()
        await eventually { library.calls.contains("enrol") }
        await settle()
        XCTAssertEqual(sheet.answers, [])
    }

    private func settle() async {
        try? await Task.sleep(nanoseconds: 200_000_000)
    }

    // MARK: Nothing is stored unasked

    private let otherAccount = Data(#"{"account":"other"}"#.utf8)

    private func enrollment(_ url: URL) -> VaultCopyEnrollment {
        VaultCopyEnrollment(vaultURL: url, indexURL: url.appendingPathExtension("index"), rootKeys: keys)
    }

    private func installWithIndex(_ url: URL) throws {
        try enrollment(url).install(sealedVault: try Data(contentsOf: url), rootKey: key,
                                    sealedIndex: Data([1]), indexKey: Data(repeating: 0x55, count: 32))
    }

    private func hostless(_ url: URL) -> VaultSessionLockController {
        VaultSessionLockController(vaultURL: url, rootKeys: keys, syncHost: nil, identityStore: store,
                                   enrolLibrary: library)
    }

    func testAnInstallWithAnIndexStoresNoFirstKey() throws {
        try installWithIndex(try vault())
        XCTAssertFalse(keys.indexKeyExists())
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testAnInstallWhoseIndexKeyCannotBeReplacedLeavesNoKey() throws {
        turnedOnBefore()
        keys.indexStoreFails = true
        let url = try vault()
        XCTAssertThrowsError(try installWithIndex(url))
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(keys.indexKeyExists())
    }

    func testAnInstallWhoseKeyCannotBeReplacedLeavesNoKey() throws {
        turnedOnBefore()
        keys.storeFailsAfterWriting = true
        let url = try vault()
        let sealed = try Data(contentsOf: url)
        XCTAssertThrowsError(try enrollment(url).install(sealedVault: sealed, rootKey: key))
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(keys.indexKeyExists())
    }

    func testAnInstallForAnotherAccountRemovesTheStoredKey() throws {
        turnedOnBefore()
        try enrollment(try vault()).install(sealedVault: otherAccount, rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(keys.exists())
    }

    func testAnotherAccountsVaultDoesNotTakeTheStoredKeyWithoutASyncHost() async throws {
        turnedOnBefore()
        let session = hostless(try vault())
        try await session.adoptEnrolledVault(sealedVault: otherAccount, rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(keys.exists())
    }

    func testSignOutWithoutASyncHostRemovesBothKeys() async throws {
        turnedOnBefore()
        let session = hostless(try vault())
        try await session.signOut()
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(keys.indexKeyExists())
    }

    func testAKeyWrittenByAFailedTurnOnIsRemoved() async throws {
        let session = await opened(try vault())
        keys.storeFailsAfterWriting = true
        do {
            try await session.turnOnDeviceUnlock(reason: "On")
            XCTFail("not stored")
        } catch {
            XCTAssertEqual(error as? ProviderError, .unavailable)
        }
        XCTAssertFalse(keys.exists())
    }

    func testALockedVaultAsksForNoVerification() async throws {
        let calls = CallCounter()
        let session = controller(try vault(), verifier: FakeVerifier(calls: calls))
        do {
            try await session.turnOnDeviceUnlock(reason: "On")
            XCTFail("locked")
        } catch {
            XCTAssertEqual(error as? ProviderError, .failed("unlock the vault first"))
        }
        XCTAssertEqual(calls.count, 0)
    }

    func testTurningOffWhileThePersonIsVerifiedStoresNothing() async throws {
        let gate = ReadGate()
        let session = await opened(try vault(), verifier: FakeVerifier(gate: gate))
        let turningOn = Task { try await session.turnOnDeviceUnlock(reason: "On") }
        await gate.reached()
        try await session.turnOffDeviceUnlock()
        await gate.open()
        do {
            try await turningOn.value
            XCTFail("turned off meanwhile")
        } catch {}
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testTurningOffWhileLockedRemovesBothKeys() async throws {
        turnedOnBefore()
        let session = controller(try vault())
        try await session.turnOffDeviceUnlock()
        XCTAssertFalse(keys.exists())
        XCTAssertFalse(keys.indexKeyExists())
        XCTAssertEqual(session.phase, .locked)
    }

    func testAnEarlierKeyThatCouldNotBeClearedIsTriedAgain() async throws {
        turnedOnBefore()
        keys.removeFails = true
        let session = controller(try vault())
        let name = "rightkit.test.once.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        do {
            try await session.turnOffDeviceUnlockOnce(defaults: defaults)
            XCTFail("not removed")
        } catch {}
        keys.removeFails = false
        try await session.turnOffDeviceUnlockOnce(defaults: defaults)
        XCTAssertFalse(keys.exists())
    }

    // MARK: The key is gone, or the faces changed

    private func afterAFaceChange(_ url: URL) async -> VaultSessionLockController {
        turnedOnBefore()
        keys.readFailure = .needsApp(.biometricsChanged)
        let session = controller(url)
        _ = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertEqual(session.phase, .biometricsInvalidated)
        return session
    }

    func testAKeyThatIsGoneLeavesTheVaultLocked() async throws {
        turnedOnBefore()
        keys.readFailure = .needsApp(.notEnrolled)
        let session = controller(try vault())
        let unlocked = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlocked)
        XCTAssertEqual(session.phase, .locked)
        XCTAssertEqual(session.lastError, "Unlock with your master password.")
    }

    func testAnotherAccountAfterAFaceChangeStoresNothing() async throws {
        let session = await afterAFaceChange(try vault())
        keys.present = false
        try await session.adoptEnrolledVault(sealedVault: otherAccount, rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testAVaultThatComesInBeforeTheTurnOffRanStoresNothing() async throws {
        let url = try vault()
        let session = await afterAFaceChange(url)
        let sealed = try Data(contentsOf: url)
        // The turn-off waits for its turn behind a lock; the vault comes in before it ran.
        let locking = Task { await session.lock() }
        let turningOff = Task { try await session.turnOffDeviceUnlock() }
        let adopting = Task { try await session.adoptEnrolledVault(sealedVault: sealed, rootKey: self.key) }
        await locking.value
        try await turningOff.value
        try await adopting.value
        XCTAssertTrue(session.isUnlocked)
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(session.deviceUnlockIsOn)
    }

    func testTurningOffAfterAFaceChangeHoldsWhenThePasswordIsTyped() async throws {
        let session = await afterAFaceChange(try vault())
        try await session.turnOffDeviceUnlock()
        let open = await session.enrolWithPassphrase(password: "p")
        XCTAssertTrue(open)
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testTurningOffWhileThePromptSeesAFaceChangeStoresNothing() async throws {
        turnedOnBefore()
        let gate = ReadGate()
        keys.readGate = gate
        keys.readFailure = .needsApp(.biometricsChanged)
        let session = controller(try vault())
        let unlocking = Task { await session.unlockWithBiometry(reason: "Unlock") }
        await gate.reached()
        try await session.turnOffDeviceUnlock()
        await gate.open()
        let unlocked = await unlocking.value
        XCTAssertFalse(unlocked)
        XCTAssertEqual(session.phase, .locked)
        let open = await session.enrolWithPassphrase(password: "p")
        XCTAssertTrue(open)
        XCTAssertEqual(keys.storeCount, 0)
        XCTAssertFalse(session.deviceUnlockIsOn)
    }

    func testAPromptThatStartsBehindAWaitingTurnOffStoresNothingWhenTheKeyCannotBeRemoved() async throws {
        turnedOnBefore()
        keys.readFailure = .needsApp(.biometricsChanged)
        keys.removeFails = true
        let session = controller(try vault())
        let locking = Task { await session.lock() }
        let turningOff = Task { try await session.turnOffDeviceUnlock() }
        let unlocking = Task { await session.unlockWithBiometry(reason: "Unlock") }
        await locking.value
        _ = await turningOff.result
        _ = await unlocking.value
        keys.removeFails = false
        let open = await session.enrolWithPassphrase(password: "p")
        XCTAssertTrue(open)
        XCTAssertEqual(keys.storeCount, 0)
    }

    // MARK: A marked key is read by nobody

    private func marked() throws -> URL {
        turnedOnBefore()
        let url = try vault()
        UnownedKeys.mark(true, url)
        return url
    }

    private func expectOff(_ body: () async throws -> Void) async {
        do {
            try await body()
            XCTFail("the key is nobody's")
        } catch {
            XCTAssertEqual(error as? ProviderError, .needsApp(.deviceUnlockOff))
        }
    }

    func testTheAppDoesNotOpenWithAMarkedKey() async throws {
        let session = controller(try marked())
        let unlocked = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertFalse(unlocked)
        XCTAssertFalse(session.deviceUnlockIsOn)
        XCTAssertEqual(keys.readReasons, [])
    }

    func testFillsAndSavesDoNotReadAMarkedKey() async throws {
        let url = try marked()
        let backend = VaultCopyBackend(library: library, vaultURL: url, rootKeys: keys)
        let request = asked
        await expectOff { _ = try await backend.fillPassword(request) }
        let writer = VaultWriter(library: library, vaultURL: url, rootKeys: keys)
        let origin = try XCTUnwrap(PlatformVerifiedOrigin(platformReported: "https://example.com"))
        await expectOff {
            _ = try await writer.saveLogin(NewLogin(origin: origin, title: "T", username: "u", password: "made up"))
        }
        XCTAssertEqual(keys.readReasons, [])
        XCTAssertEqual(library.calls, [])
    }

    func testTheChooserDoesNotReadAMarkedKey() async throws {
        let url = try marked()
        let index = url.appendingPathExtension("index")
        try Data([1]).write(to: index)
        let backend = VaultCopyBackend(library: IndexedOnlyLibrary(), vaultURL: url, rootKeys: keys, indexURL: index,
                                       chooserKeys: keys)
        await expectOff { _ = try await backend.passwordCandidates(forServiceURLs: ["https://example.com"]) }
        XCTAssertEqual(keys.pairReadReasons, [])
    }

    func testAnInstallDoesNotReplaceAMarkedKey() throws {
        let url = try marked()
        try enrollment(url).install(sealedVault: try Data(contentsOf: url), rootKey: key)
        XCTAssertEqual(keys.storeCount, 0)
    }

    func testTurningOnAgainClearsTheMark() async throws {
        let url = try vault()
        let session = await opened(url)
        UnownedKeys.mark(true, url)
        try await session.turnOnDeviceUnlock(reason: "On")
        XCTAssertTrue(session.deviceUnlockIsOn)
    }

    func testAPasskeyIsNotMadeWhenThePersonIsNotVerified() async throws {
        let url = try vault()
        let session = await opened(url, verifier: FakeVerifier(failure: .userCancelled))
        let writer = VaultWriter(library: library, vaultURL: url, rootKeys: keys)
        let browser = VaultBrowserViewModel(library: library, vaultURL: url, session: session, writer: writer)
        do {
            _ = try await browser.createPasskey(VaultPasskeyDraft(rpID: "example.com", userName: "alice",
                                                                  clientDataHash: Data(repeating: 7, count: 32)))
            XCTFail("not verified")
        } catch {
            XCTAssertEqual(error as? ProviderError, .userCancelled)
        }
        XCTAssertFalse(library.calls.contains("createPasskey"))
    }
}
#endif

#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import AuthenticationServices

// MARK: - A phone that fails part way

@available(iOS 17.0, macOS 14.0, *)
@MainActor
final class VaultPhoneFaultTests: XCTestCase {
    private let library = FakePhoneVaultLibrary()
    private let keys = MockChooserKeyStore()
    private let device = InMemoryDeviceKeyStore()
    private let identities = RecordingIdentityStore()
    private let vaultLibrary = FullFakeVaultLibrary()
    private let key = Data(repeating: 3, count: 32)

    private func vaultFile() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("vault.rkpv")
        try Data([1]).write(to: url)
        return url
    }

    private func ownDefaults() throws -> UserDefaults {
        let name = "rightkit.test.fault.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        return try XCTUnwrap(UserDefaults(suiteName: name))
    }

    private func makeSession(_ url: URL) -> VaultSessionLockController {
        let library = vaultLibrary
        let host = ProviderSyncHost(vaultURL: url, rootKeys: keys, store: identities) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }
        return VaultSessionLockController(vaultURL: url, rootKeys: keys, syncHost: host, identityStore: identities,
                                          enrolLibrary: library)
    }

    private func makePhone(_ url: URL, _ session: VaultSessionLockController, _ defaults: UserDefaults) -> VaultPhoneSync {
        VaultPhoneSync(library: library, vaultURL: url, session: session, deviceKeys: device, defaults: defaults)
    }

    private func adopt(_ phone: VaultPhoneSync, _ account: String) async throws {
        try await phone.adopt(account: account, origin: "https://w.example.workers.dev",
                              signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                              rootKey: key)
    }

    func testAChangeElsewhereRunsAPassAndTheSameMarkDoesNot() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        let before = library.syncRequests.count
        library.liveReplies = [#"{"mark":"a-1"}"#, #"{"mark":"a-2"}"#]
        await phone.listen()
        XCTAssertEqual(library.liveMarks, [nil, "a-1", "a-2"])
        XCTAssertEqual(library.syncRequests.count, before + 2)

        let drops = library.drops
        await session.lock()
        XCTAssertGreaterThan(library.drops, drops)
        await phone.listen()
        XCTAssertEqual(library.liveMarks.count, 3, "a locked vault does not listen")
    }

    func testAChangeWhosePassFailedIsAskedForAgain() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        library.liveReplies = [#"{"mark":"a-1"}"#, #"{"mark":"a-1"}"#]
        library.nextSyncReply = #"{"code":"offline","message":"made up","revoked":false}"#
        library.onSync = { [library] in
            library.onSync = { library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false}"# }
        }
        await phone.listen()
        XCTAssertEqual(library.liveMarks, [nil, nil, "a-1"], "the mark is kept once a pass got through")
    }

    func testAnUnlockThatFailsSaysWhy() async throws {
        let session = makeSession(try vaultFile())
        let cases: [(ProviderError, VaultUnlockFailure)] = [
            (.needsApp(.vaultKeyMismatch), .wrongPassword),
            (.failed("the vault library failed"), .storeUnreadable),
            (.needsApp(.vaultUnreadable), .vaultDamaged),
        ]
        for (thrown, expected) in cases {
            vaultLibrary.enrolFailure = thrown
            let opened = await session.enrolWithPassphrase(password: "made up words")
            XCTAssertFalse(opened)
            XCTAssertEqual(session.unlockFailure, expected)
            XCTAssertEqual(session.phase, .locked)
        }
        vaultLibrary.enrolFailure = nil
        let opened = await session.enrolWithPassphrase(password: "made up words")
        XCTAssertTrue(opened)
        XCTAssertNil(session.unlockFailure)
    }

    func testASignOutThatStopsPartWaySaysSoAndIsTakenUpAfterARestart() async throws {
        let url = try vaultFile()
        let defaults = try ownDefaults()
        let session = makeSession(url)
        let first = makePhone(url, session, defaults)
        try await adopt(first, "acct_made_up")
        library.wipeFails = true
        do {
            try await first.forget()
            XCTFail("the files are still there")
        } catch {
            XCTAssertEqual(error as? VaultSignOutError, .incomplete([.vaultFiles]))
        }
        XCTAssertTrue(first.signOutUnfinished)
        XCTAssertEqual(first.signOutError, .incomplete([.vaultFiles]))

        let restarted = makePhone(url, self.makeSession(url), defaults)
        XCTAssertTrue(restarted.signOutUnfinished && restarted.isSetUp)
        library.wipeFails = false
        try await restarted.forget()
        XCTAssertFalse(restarted.signOutUnfinished || restarted.isSetUp)
        XCTAssertNil(restarted.signOutError)
        XCTAssertFalse(makePhone(url, self.makeSession(url), defaults).signOutUnfinished)
    }

    func testAPhoneWhoseVaultIsGoneCanBeSetUpAgain() async throws {
        let url = try vaultFile()
        let defaults = try ownDefaults()
        try await adopt(makePhone(url, makeSession(url), defaults), "acct_old")
        // As a sign-out of an earlier version left it: the address, and no vault.
        try FileManager.default.removeItem(at: url)
        let stranded = makePhone(url, makeSession(url), defaults)
        XCTAssertTrue(stranded.signOutUnfinished)
        try Data([2]).write(to: url)
        try await adopt(stranded, "acct_new")
        XCTAssertTrue(stranded.isSetUp)
        XCTAssertFalse(stranded.signOutUnfinished)
        XCTAssertNil(try device.loadDeviceState(account: "acct_old"))
    }

    func testNamesLeftInAutoFillAreReportedAndDoNotStopANewSetUp() async throws {
        let url = try vaultFile()
        let defaults = try ownDefaults()
        let phone = makePhone(url, makeSession(url), defaults)
        try await adopt(phone, "acct_made_up")
        await identities.failRemoval(true)
        do {
            try await phone.forget()
            XCTFail("the names are still offered")
        } catch {
            XCTAssertEqual(error as? VaultSignOutError, .incomplete([.autoFillNames]))
        }
        XCTAssertTrue(phone.signOutUnfinished)
        XCTAssertFalse(phone.isSetUp)
        try Data([2]).write(to: url)
        try await adopt(phone, "acct_new")
        XCTAssertFalse(phone.signOutUnfinished)
    }

    func testNothingIsRemovedWhileChangesAreUnsent() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"pending_ops":1}"#
        do {
            try await phone.sendThenForget()
            XCTFail("one change is not on the server")
        } catch {
            XCTAssertEqual(error as? VaultSignOutError, .notSent)
        }
        // A locked vault runs no pass, whatever the last one said.
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0}"#
        await phone.sync()
        await session.lock()
        do {
            try await phone.sendThenForget()
            XCTFail("no pass ran")
        } catch {
            XCTAssertEqual(error as? VaultSignOutError, .notSent)
        }
        XCTAssertTrue(phone.isSetUp)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))

        let open = await session.enrolWithPassphrase(password: "made up words")
        XCTAssertTrue(open)
        try await phone.sendThenForget()
        XCTAssertFalse(phone.isSetUp)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    func testALoginOfTheSameUserNameIsOfferedForUpdateAndNothingIsWrittenFirst() async throws {
        let url = try vaultFile()
        keys.present = true
        let backend = VaultCopyBackend(library: vaultLibrary, vaultURL: url, rootKeys: keys, writes: true)
        let request = PasswordSaveRequest(serviceURL: "https://example.com", title: "", user: "person",
                                          password: "made up words")
        vaultLibrary.updateMatchJSON = #"{"match":{"id":"login_1","title":"Site","revision":4}}"#
        let offered = try await backend.savePasswordOrOfferUpdate(request)
        let candidate = PasswordUpdateCandidate(recordID: "login_1", title: "Site", revision: 4)
        XCTAssertEqual(offered, .canUpdate(candidate))
        XCTAssertFalse(vaultLibrary.calls.contains("saveLogin"))
        let updated = try await backend.updatePassword(request, replacing: candidate)
        XCTAssertEqual(updated, "login_1")
        XCTAssertEqual(vaultLibrary.calls.last, "updateLogin login_1 4")

        vaultLibrary.updateMatchJSON = #"{"match":null}"#
        let saved = try await backend.savePasswordOrOfferUpdate(request)
        XCTAssertEqual(saved, .saved("login_2"))
        XCTAssertEqual(VaultCopyStatus.providerError(14), .itemChanged)
    }

    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<2000 where !condition() {
            try? await Task.sleep(nanoseconds: 1_000_000)
        }
    }

    private func refused(_ expected: VaultSignOutError, _ body: () async throws -> Void) async {
        do {
            try await body()
            XCTFail("expected \(expected)")
        } catch {
            XCTAssertEqual(error as? VaultSignOutError, expected)
        }
    }

    func testAPassWithAProblemOrAnUnfinishedRecoveryIsNotAllSent() async throws {
        let url = try vaultFile()
        let phone = makePhone(url, makeSession(url), try ownDefaults())
        try await phone.adopt(account: "acct_made_up", origin: "https://w.example.workers.dev",
                              signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                              rootKey: key,
                              pendingRecovery: VaultPendingRecoveryCodes(oldCode: "RPR1-OLD", newCode: "RPR1-NEW"))
        for reply in [
            // The unfinished one first: a pass that says `recovered` ends the recovery.
            #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0,"recovered":false}"#,
            #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0,"recovered":true,"problem":"made up"}"#,
        ] {
            library.nextSyncReply = reply
            await refused(.notSent) { try await phone.sendThenForget() }
        }
        XCTAssertTrue(phone.isSetUp && FileManager.default.fileExists(atPath: url.path))
    }

    func testWhatRustFindsUnsentAtTheWipeKeepsEverything() async throws {
        let url = try vaultFile()
        let phone = makePhone(url, makeSession(url), try ownDefaults())
        try await adopt(phone, "acct_made_up")
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0}"#
        library.unsentOnDisk = true
        await refused(.notSent) { try await phone.sendThenForget() }
        XCTAssertTrue(phone.isSetUp && !phone.signOutUnfinished)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        XCTAssertNotNil(try device.loadDeviceState(account: "acct_made_up"))
    }

    func testTheKeychainGivesUpTheEncryptionSeedOnceTheVaultKeepsIt() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        func fields(_ request: Data?) throws -> [String: Any] {
            try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(request)) as? [String: Any])
        }
        func seed() throws -> Data? { try device.loadDeviceState(account: "acct_made_up")?.encSeed }
        let whole = try XCTUnwrap(try seed())
        XCTAssertEqual(whole.count, 32)

        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0,"enc_seed_kept":false}"#
        await phone.sync()
        XCTAssertEqual(try seed(), whole, "a vault that did not keep it leaves it here")

        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"pending_ops":0,"enc_seed_kept":true}"#
        await phone.sync()
        XCTAssertEqual(try fields(library.syncRequests.last)["enc_seed_b64"] as? String, whole.base64EncodedString())
        XCTAssertEqual(try seed(), Data())
        await phone.sync()
        let later = try fields(library.syncRequests.last)
        XCTAssertNil(later["enc_seed_b64"])
        XCTAssertNotNil(later["sign_seed_b64"])

        try? await phone.sendThenForget()
        let wipe = try XCTUnwrap(try library.accountRequests.map(fields).first { $0["op"] as? String == "wipe_sent" })
        XCTAssertNil(wipe["enc_seed_b64"])
        XCTAssertNotNil(wipe["root_key_b64"])
    }

    func testAPassThatAnswersAfterASignOutChangesNothing() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        let rotated = Data(repeating: 9, count: 32).base64EncodedString()
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"root_key_b64":"\#(rotated)"}"#
        let gate = DispatchSemaphore(value: 0)
        library.holdNextSync = gate
        let pass = Task { await phone.sync() }
        await eventually { library.syncHeld }
        let out = Task { try await phone.forget() }
        await eventually { phone.signOutUnfinished }
        gate.signal()
        try await out.value
        await pass.value
        XCTAssertFalse(session.isUnlocked)
        XCTAssertEqual(phone.state, .never)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.appendingPathExtension("sync").path))
    }

    func testALockDuringAPassThatBringsANewRootKeyStaysLocked() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        // Face ID is on: a key is stored, and it is the old one.
        try keys.store(Data(repeating: 3, count: 32))
        let fresh = Data(repeating: 9, count: 32)
        let rotated = fresh.base64EncodedString()
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"root_key_b64":"\#(rotated)"}"#
        let gate = DispatchSemaphore(value: 0)
        library.holdNextSync = gate
        let pass = Task { await phone.sync() }
        await eventually { library.syncHeld }
        await session.lock()
        gate.signal()
        await pass.value
        XCTAssertFalse(session.isUnlocked)
        XCTAssertEqual(keys.storedKey, fresh, "Face ID would open nothing with the old key")
    }

    func testASessionUnlockedAgainDuringAPassTakesTheNewRootKey() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        // Face ID is on: a key is stored, and it is the old one.
        try keys.store(Data(repeating: 3, count: 32))
        let fresh = Data(repeating: 9, count: 32)
        let rotated = fresh.base64EncodedString()
        library.nextSyncReply = #"{"code":"ok","message":"ok","revoked":false,"root_key_b64":"\#(rotated)"}"#
        let gate = DispatchSemaphore(value: 0)
        library.holdNextSync = gate
        let pass = Task { await phone.sync() }
        await eventually { library.syncHeld }
        await session.lock()
        let opened = await session.unlockWithBiometry(reason: "Unlock")
        XCTAssertTrue(opened && session.isUnlocked)
        gate.signal()
        await pass.value
        XCTAssertTrue(session.isUnlocked)
        let held = try await session.withActiveRootKey { $0 }
        XCTAssertEqual(held, fresh)
        XCTAssertEqual(keys.storedKey, fresh, "Face ID would open nothing with the old key")
    }

    func testAFailedSetUpKeepsTheAccountUntilItsKeysAreCleared() async throws {
        let url = try vaultFile()
        let phone = makePhone(url, makeSession(url), try ownDefaults())
        device.failClear = true
        do {
            try await phone.adopt(account: "acct_made_up", origin: "https://w.example.workers.dev",
                                  signSeed: Data(repeating: 1, count: 32), encSeed: Data(repeating: 2, count: 32),
                                  rootKey: Data([1]))
            XCTFail("a short root key is no set-up")
        } catch {}
        XCTAssertTrue(phone.isSetUp && phone.signOutUnfinished)
        device.failClear = false
        try await phone.forget()
        XCTAssertNil(try device.loadDeviceState(account: "acct_made_up"))
        XCTAssertFalse(phone.isSetUp)
    }

    func testAnotherAccountIsRefusedWhileTheOldKeysCannotBeCleared() async throws {
        let url = try vaultFile()
        let defaults = try ownDefaults()
        try await adopt(makePhone(url, makeSession(url), defaults), "acct_old")
        try FileManager.default.removeItem(at: url)
        let phone = makePhone(url, makeSession(url), defaults)
        device.failClear = true
        try Data([2]).write(to: url)
        await refused(.incomplete([.deviceKeys])) { try await self.adopt(phone, "acct_new") }
        XCTAssertTrue(phone.isSetUp && phone.signOutUnfinished)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        XCTAssertNil(try device.loadDeviceState(account: "acct_new"))
        device.failClear = false
        try Data([2]).write(to: url)
        try await adopt(phone, "acct_new")
        XCTAssertNil(try device.loadDeviceState(account: "acct_old"))
    }

    func testARevocationThatRemovesOnlyPartSaysWhatIsLeft() async throws {
        let url = try vaultFile()
        let session = makeSession(url)
        let phone = makePhone(url, session, try ownDefaults())
        try await adopt(phone, "acct_made_up")
        library.nextSyncReply = #"{"code":"self_revoked","message":"removed","revoked":true}"#
        library.wipeFails = true
        await refused(.incomplete([.vaultFiles])) { try await phone.sendThenForget() }
        XCTAssertEqual(session.phase, .revoked)
    }

    #if os(macOS)
    /// `distinct` gives each request a context of its own; otherwise both share one, as one view controller's do.
    private func replaced(distinct: Bool) async -> (endsAtSecond: Int, ends: Int, shown: Int) {
        let controller = FaultController(nibName: nil, bundle: nil)
        var ends = 0
        controller.cancelSystemRequest = { _ in ends += 1 }
        let shared = NSExtensionContext()
        controller.systemContext = { distinct ? NSExtensionContext() : shared }
        let backend = OfferingBackend()
        controller.backend = backend
        let gate = ReadGate()
        backend.listGate = gate
        controller.prepareCredentialList(for: [])
        await gate.reached()
        backend.listGate = nil
        controller.prepareCredentialList(for: [])
        let atSecond = ends
        await eventually { controller.noMatches.count == 1 }
        await gate.open()
        for _ in 0..<50 { await Task.yield() }
        controller.noMatches.first?()
        return (atSecond, ends, controller.noMatches.count)
    }

    func testANewRequestWhileOneIsBusyIsServedAndEachContextEndsOnce() async {
        let own = await replaced(distinct: true)
        XCTAssertEqual(own.endsAtSecond, 1)
        XCTAssertEqual(own.ends, 2)
        XCTAssertEqual(own.shown, 1, "the replaced request shows nothing")
        let shared = await replaced(distinct: false)
        XCTAssertEqual(shared.endsAtSecond, 0)
        XCTAssertEqual(shared.ends, 1)
        XCTAssertEqual(shared.shown, 1)
    }

    func testANewRequestOverAFailureEndsTheFailedOne() async {
        let controller = FaultController(nibName: nil, bundle: nil)
        var ends = 0
        controller.cancelSystemRequest = { _ in ends += 1 }
        controller.systemContext = { NSExtensionContext() }
        controller.prepareCredentialList(for: [])
        XCTAssertEqual(controller.shown, [.unavailable])
        controller.backend = OfferingBackend()
        controller.prepareCredentialList(for: [])
        XCTAssertEqual(ends, 1)
        await eventually { controller.noMatches.count == 1 }
        controller.close?()
        XCTAssertEqual(ends, 1, "the old failure's close ends nothing more")
    }

    func testASecondTapIsIgnoredAndASwipedFailureEndsTheRequest() async throws {
        let controller = FaultController(nibName: nil, bundle: nil)
        var codes: [Int] = []
        controller.cancelSystemRequest = { codes.append($0.code) }
        let backend = VaultCopyBackend(library: vaultLibrary, vaultURL: try vaultFile(), rootKeys: keys)
        let gate = ReadGate()
        controller.requests.run(backend, stale: nil) { _ in
            await gate.pass()
            throw ProviderError.refused("made up")
        }
        await gate.reached()
        controller.requests.run(backend, stale: nil) { _ in { XCTFail("the second tap is not answered") } }
        await eventually { !controller.shown.isEmpty }
        XCTAssertEqual(controller.shown, [])
        await gate.open()
        await eventually { controller.close != nil }
        XCTAssertEqual(controller.shown, [.refused])
        controller.viewDidDisappear()
        XCTAssertEqual(codes, [ASExtensionError.Code.failed.rawValue], "swiped away is closed")
        controller.close?()
        XCTAssertEqual(codes.count, 1)
    }

    func testAFailedRequestIsShownAndEndsOnceWhenClosed() async throws {
        let controller = FaultController(nibName: nil, bundle: nil)
        var codes: [Int] = []
        controller.cancelSystemRequest = { codes.append($0.code) }
        let backend = VaultCopyBackend(library: vaultLibrary, vaultURL: try vaultFile(), rootKeys: keys)
        controller.requests.run(backend, stale: nil) { _ in throw ProviderError.refused("made up") }
        await eventually { controller.close != nil }
        XCTAssertEqual(controller.shown, [.refused])
        XCTAssertEqual(codes, [], "the request stays open while the person reads")
        controller.close?()
        controller.close?()
        XCTAssertEqual(codes, [ASExtensionError.Code.failed.rawValue])
    }

    func testAnOfferedUpdateIsWrittenOnceAndOnlyWhenChosen() async throws {
        let controller = FaultController(nibName: nil, bundle: nil)
        let backend = OfferingBackend()
        controller.backend = backend
        var codes: [Int] = []
        controller.cancelSystemRequest = { codes.append($0.code) }
        var finished = 0
        let request = PasswordSaveRequest(serviceURL: "https://example.com", title: "", user: "person",
                                          password: "made up words")
        controller.save(request) { finished += 1 }
        await eventually { controller.update != nil }
        XCTAssertEqual(backend.writes, [])
        controller.update?()
        controller.update?()
        // Too late: the write has started.
        controller.abandon?()
        await eventually { finished == 1 }
        XCTAssertEqual(backend.writes, ["update"])
        XCTAssertEqual(finished, 1)
        XCTAssertEqual(codes, [])
    }
    #endif
}

#if os(macOS)
private final class OfferingBackend: CredentialBackend, @unchecked Sendable {
    var writes: [String] = []
    var listGate: ReadGate?
    func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill { throw ProviderError.unavailable }
    func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion { throw ProviderError.unavailable }
    func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration {
        throw ProviderError.unavailable
    }
    func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] {
        if let listGate { await listGate.pass() }
        return []
    }
    func savePasswordOrOfferUpdate(_ request: PasswordSaveRequest) async throws -> PasswordSaveOutcome {
        .canUpdate(PasswordUpdateCandidate(recordID: "login_1", title: "Site", revision: 4))
    }
    func updatePassword(_ request: PasswordSaveRequest,
                        replacing candidate: PasswordUpdateCandidate) async throws -> String {
        writes.append("update")
        return candidate.recordID
    }
}

@available(macOS 14.0, *)
private final class FaultController: VaultProviderController {
    var backend: CredentialBackend?
    var shown: [VaultProviderFailure] = []
    var close: (() -> Void)?
    var update: (() -> Void)?
    var abandon: (() -> Void)?
    var noMatches: [() -> Void] = []
    override func presentNoMatch(sites: [String], oneTimeCodesOnly: Bool, onClose: @escaping () -> Void) {
        noMatches.append(onClose)
    }
    override func loadView() { view = NSView(frame: NSRect(x: 0, y: 0, width: 100, height: 100)) }
    override func makeEnvironment() -> ProviderEnvironment? {
        backend.map { ProviderEnvironment(backend: $0, identitySync: nil) }
    }
    override var offersPasswordUpdate: Bool { true }
    override func presentPasswordUpdate(site: String, userName: String, title: String, onUpdate: @escaping () -> Void,
                                        onSaveNew: @escaping () -> Void, onCancel: @escaping () -> Void) {
        update = onUpdate
        abandon = onCancel
    }
    override func presentFailure(_ failure: VaultProviderFailure, during task: VaultProviderTask,
                                 onClose: @escaping () -> Void) {
        shown.append(failure)
        close = onClose
    }
}
#endif

private final class ReadyKeys: RootKeyStore, @unchecked Sendable {
    let protection = RootKeyProtection.biometryCurrentSet
    var reads = 0
    func store(_ key: Data) throws {}
    func read(reason: String) async throws -> Data {
        reads += 1
        return Data(repeating: 7, count: 32)
    }
    func exists() -> Bool { true }
    func remove() throws {}
}

private final class SyncingController: VaultProviderController {
    var made: ProviderEnvironment?
    var lists: [[String]] = []
    var choose: ((PasswordIdentityRecord) -> Void)?
    override func loadView() { view = NSView(frame: NSRect(x: 0, y: 0, width: 100, height: 100)) }
    override func makeEnvironment() -> ProviderEnvironment? { made }
    override func presentNoMatch(sites: [String], oneTimeCodesOnly: Bool, onClose: @escaping () -> Void) { lists.append([]) }
    override func presentCandidates(_ candidates: [PasswordIdentityRecord],
                                    onSelect: @escaping (PasswordIdentityRecord) -> Void,
                                    onCancel: @escaping () -> Void) {
        lists.append(candidates.map(\.recordID))
        choose = onSelect
    }
}

private actor KeptIdentityStore: IdentityStoreClient {
    private(set) var kept: Set<IdentityRecord> = []
    private(set) var saves = 0
    /// Runs inside a save, before it lands.
    private var duringSave: (@Sendable () -> Void)?
    func onSave(_ body: @escaping @Sendable () -> Void) { duringSave = body }
    func isEnabled() async -> Bool { true }
    func replaceAll(_ records: [IdentityRecord]) async throws { kept = Set(records) }
    func removeAll() async throws { kept = [] }
    func remove(_ records: [IdentityRecord]) async throws { kept.subtract(records) }
    func save(_ records: [IdentityRecord]) async throws {
        saves += 1
        duringSave?()
        kept.formUnion(records)
    }
}

@MainActor
final class VaultAutoFillSyncTests: XCTestCase {
    private let library = FakePhoneVaultLibrary()
    private let keys = ReadyKeys()
    private let devices = InMemoryDeviceKeyStore()

    private func listing(_ ids: [String]) -> String {
        let logins = ids.map { #"{"record_id":"\#($0)","title":"Made up","user":"u","origins":["https://shop.example"]}"# }
        return #"{"version":1,"passwords":[\#(logins.joined(separator: ","))],"passkeys":[]}"#
    }

    private func open() throws -> (SyncingController, UserDefaults) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let name = "rightkit.test.autofill.\(UUID().uuidString)"
        addTeardownBlock {
            try? FileManager.default.removeItem(at: dir)
            UserDefaults.standard.removePersistentDomain(forName: name)
        }
        let url = dir.appendingPathComponent("vault.rkpv")
        try Data([1]).write(to: url)
        let shared = try XCTUnwrap(UserDefaults(suiteName: name))
        VaultSyncAddress(account: "acct_made_up", origin: "https://sync.example").write(shared)
        try devices.saveDeviceState(VaultPersistedDeviceState(
            account: "acct_made_up", deviceID: "", rootDevice: "", signSeed: Data(repeating: 1, count: 32),
            encSeed: Data(repeating: 2, count: 32), syncSnapshotJSON: ""))
        try devices.saveSigningSeed(account: "acct_made_up", signSeed: Data(repeating: 1, count: 32))
        let sync = VaultAutoFillSync(library: library, vaultURL: url, deviceKeys: devices, shared: shared)
        let backend = VaultCopyBackend(library: library, vaultURL: url, rootKeys: keys, writes: true, sync: sync)
        let controller = SyncingController()
        controller.cancelSystemRequest = { _ in }
        controller.made = ProviderEnvironment(backend: backend, identitySync: nil, vaultSync: sync)
        return (controller, shared)
    }

    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<2000 where !condition() { try? await Task.sleep(nanoseconds: 1_000_000) }
        XCTAssertTrue(condition())
    }

    private let site = [ASCredentialServiceIdentifier(identifier: "https://shop.example", type: .URL)]

    func testWhatAnotherDeviceSavedJoinsTheOpenListWithOneVerification() async throws {
        let (controller, _) = try open()
        library.listing = listing(["old"])
        library.onSync = { [library] in library.listing = self.listing(["old", "new"]) }
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 2 }
        XCTAssertEqual(controller.lists, [["old"], ["old", "new"]])
        XCTAssertEqual(keys.reads, 1)
        let asked = try XCTUnwrap(library.syncRequests.last.flatMap {
            try JSONSerialization.jsonObject(with: $0) as? [String: Any]
        })
        XCTAssertEqual(asked["autofill"] as? Bool, true)
        XCTAssertEqual(library.prepared.count, 1)
    }

    func testAChosenListIsNotReplacedAndANewItemFillsAnEmptyOne() async throws {
        let (controller, _) = try open()
        library.listing = listing([])
        library.onSync = { [library] in library.listing = self.listing(["new"]) }
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 2 }
        XCTAssertEqual(controller.lists, [[], ["new"]])

        let gate = DispatchSemaphore(value: 0)
        library.holdNextSync = gate
        library.onSync = { [library] in library.listing = self.listing(["new", "newer"]) }
        library.listing = listing(["new"])
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 3 && self.library.syncHeld }
        controller.choose?(PasswordIdentityRecord(recordID: "new", title: "", user: "u", origins: ["https://shop.example"]))
        gate.signal()
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(controller.lists.count, 3)
    }

    func testNothingIsAskedWithoutAnAddressOrWithARecoveryToFinish() async throws {
        let (controller, shared) = try open()
        library.listing = listing(["old"])
        VaultSyncAddress.remove(shared)
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 1 }
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertTrue(library.prepared.isEmpty)
        VaultSyncAddress(account: "acct_made_up", origin: "https://sync.example").write(shared)
        try devices.updateSyncSnapshot(account: "acct_made_up", snapshotJSON: "{}")
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 2 }
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertTrue(library.syncRequests.isEmpty)
    }

    private func coordinator(_ store: KeptIdentityStore) -> IdentitySyncCoordinator {
        struct Nothing: IdentitySource { func identities() async throws -> [IdentityRecord] { [] } }
        return IdentitySyncCoordinator(source: Nothing(), store: store)
    }

    func testASignOutWhileANewerListIsOnItsWayLeavesNoNamesBehind() async throws {
        let store = KeptIdentityStore()
        // The app signs out in its own process: all this one sees is that the address is gone.
        for dismissed in [false, true] {
            let (controller, shared) = try open()
            controller.made = ProviderEnvironment(backend: try XCTUnwrap(controller.made).backend,
                                                  identitySync: coordinator(store), vaultSync: controller.made?.vaultSync)
            let gate = DispatchSemaphore(value: 0)
            library.listing = listing(["old"])
            library.syncHeld = false
            library.holdNextSync = gate
            controller.prepareCredentialList(for: site)
            await eventually { library.syncHeld }
            if dismissed { controller.cancel(.userCanceled) }
            VaultSyncAddress.remove(shared)
            gate.signal()
            try await Task.sleep(nanoseconds: 100_000_000)
            let (kept, saves) = await (store.kept, store.saves)
            XCTAssertTrue(kept.isEmpty)
            XCTAssertEqual(saves, 0)
        }
    }

    func testANewerListJoinsTheSuggestionsWhileTheAccountIsHere() async throws {
        let store = KeptIdentityStore()
        let (controller, _) = try open()
        controller.made = ProviderEnvironment(backend: try XCTUnwrap(controller.made).backend,
                                              identitySync: coordinator(store), vaultSync: controller.made?.vaultSync)
        library.listing = listing(["old"])
        library.onSync = { [library] in library.listing = self.listing(["old", "new"]) }
        controller.prepareCredentialList(for: site)
        await eventually { controller.lists.count == 2 }
        let kept = await store.kept
        XCTAssertEqual(kept.count, 2)
    }

    func testNamesWrittenDuringASignOutAreTakenBack() async throws {
        let store = KeptIdentityStore()
        let sync = coordinator(store)
        let (_, shared) = try open()
        let address = VaultSyncAddress.read(shared)
        let names = IdentityRecord.records(from: try VaultIdentities.decode(Data(listing(["old"]).utf8)))
        XCTAssertFalse(names.isEmpty)
        nonisolated(unsafe) let defaults = shared
        await store.onSave { VaultSyncAddress.remove(defaults) }
        await sync.remember(names, since: sync.generation.current) { VaultSyncAddress.read(defaults) == address }
        let (kept, saves) = await (store.kept, store.saves)
        XCTAssertEqual(saves, 1)
        XCTAssertTrue(kept.isEmpty)
    }

    func testTheDownloadBeforeFaceIDReadsOnlyTheSigningSeed() async throws {
        let (controller, _) = try open()
        devices.refuseFullReads = true
        library.listing = listing(["old"])
        controller.prepareCredentialList(for: site)
        await eventually { library.prepared.count == 1 }
        let asked = try XCTUnwrap(try JSONSerialization.jsonObject(with: library.prepared[0]) as? [String: Any])
        XCTAssertEqual(Set(asked.keys), ["state_path", "account", "origin", "sign_seed_b64"])
    }

    func testACancelledRequestDropsWhatWasDownloadedForIt() throws {
        let (controller, _) = try open()
        controller.prepareCredentialList(for: site)
        let drops = library.drops
        controller.cancel(.userCanceled)
        XCTAssertGreaterThan(library.drops, drops)
    }

    func testOnlyFillablePasskeysOfTheSiteAreOffered() throws {
        func passkey(_ id: UInt8, _ rp: String, fillable: Bool = true) throws -> PasskeyIdentityRecord {
            let b64 = Base64URL.encode(Data([id]))
            let json = #"{"record_id":"\#(id)","rp_id":"\#(rp)","user_name":"u","user_display_name":"","credential_id":"\#(b64)","user_handle":"AQ","fillable":\#(fillable)}"#
            return try JSONDecoder().decode(PasskeyIdentityRecord.self, from: Data(json.utf8))
        }
        let all = VaultIdentities(version: 1, passwords: [], passkeys: [
            try passkey(1, "shop.example"), try passkey(2, "shop.example", fillable: false),
            try passkey(3, "other.example"), try passkey(4, "shop.example"),
        ])
        XCTAssertEqual(all.choices(forServiceURLs: [], rpID: "shop.example").passkeys.map(\.recordID), ["1", "4"])
        XCTAssertEqual(all.choices(forServiceURLs: [], rpID: "shop.example", allowed: [Data([4])]).passkeys.map(\.recordID), ["4"])
        XCTAssertTrue(all.choices(forServiceURLs: []).isEmpty)
    }
}
#endif
