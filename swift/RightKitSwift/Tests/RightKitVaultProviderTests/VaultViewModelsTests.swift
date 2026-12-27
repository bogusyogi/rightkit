#if canImport(CryptoKit) && canImport(AuthenticationServices) && !os(watchOS)
import CryptoKit
import Foundation
import XCTest
@testable import RightKitVaultProvider

// MARK: - Test Fakes

private final class MockChooserKeyStore: ChooserKeySessionStore, @unchecked Sendable {
    var protection: RootKeyProtection = .biometryCurrentSet
    var present = true
    var indexPresent = true
    var storedKey = Data(repeating: 0x11, count: 32)
    var storedIndexKey = Data(repeating: 0x22, count: 32)
    var readFailure: ProviderError?
    var readReasons: [String] = []
    var pairReadReasons: [String] = []
    var removeCount = 0
    var removeIndexCount = 0

    func store(_ key: Data) throws { storedKey = key; present = true }
    func storeIndexKey(_ key: Data) throws { storedIndexKey = key; indexPresent = true }
    func read(reason: String) async throws -> Data {
        readReasons.append(reason)
        if let readFailure { throw readFailure }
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
    private(set) var replaces: [[IdentityRecord]] = []
    private(set) var clears = 0

    func isEnabled() async -> Bool { enabled }
    func replaceAll(_ records: [IdentityRecord]) async throws { replaces.append(records) }
    func removeAll() async throws { clears += 1 }
    func remove(_ records: [IdentityRecord]) async throws {}
}

private actor FakePairingTransport: VaultPairingTransport {
    var posted: [(kind: String, body: String)] = []
    var deleted = 0
    var queuedResponses: [VaultPairingMessage] = []

    func enqueue(_ message: VaultPairingMessage) {
        queuedResponses.append(message)
    }

    func postMessage(invitation: VaultPairingInvitation, kind: String, body: String) async throws -> Int {
        posted.append((kind, body))
        return posted.count
    }

    func pollMessages(invitation: VaultPairingInvitation, after: Int) async throws -> VaultPairingPollResponse {
        let matching = queuedResponses.filter { $0.n > after }
        return VaultPairingPollResponse(messages: matching)
    }

    func deleteSlot(invitation: VaultPairingInvitation) async throws {
        deleted += 1
    }
}

private actor FakeRecoveryTransport: VaultRecoveryTransport {
    var challenge = RecoveryChallengeResponse(challenge: "nonce-123", audience: "ward-sync", expiresAt: 9_999_999_999)
    var session = RecoverySessionResponse(token: "rec-tok-1", expiresAt: 9_999_999_999, scope: "recovery")
    var bundle = RecoveryBundleResponse(meta: "{}", generation: 3, rosterCount: 2, sealedVaultBase64: Data([1, 2, 3]).base64EncodedString())
    var enrolledNewVerifier: String?
    var failure: VaultRecoveryTransportError?

    func requestChallenge(origin: URL, account: String, lookupHex: String) async throws -> RecoveryChallengeResponse {
        if let failure { throw failure }
        return challenge
    }

    func openSession(origin: URL, account: String, lookupHex: String, challenge: String, signatureHex: String) async throws -> RecoverySessionResponse {
        if let failure { throw failure }
        return session
    }

    func fetchBundle(origin: URL, recoveryToken: String) async throws -> RecoveryBundleResponse {
        if let failure { throw failure }
        return bundle
    }

    func enrollRecoveredDevice(origin: URL, recoveryToken: String, entryJSON: String, statementJSON: String, newVerifierHex: String) async throws {
        if let failure { throw failure }
        enrolledNewVerifier = newVerifierHex
    }
}

private actor FakeSyncTransport: VaultSyncTransport {
    var roster: [VaultRosterEntry] = []
    var pulled: [VaultRemoteLogEntry] = []
    var nextCursor: Int64 = 10
    var pushedBatches: [[VaultOfflineMutation]] = []
    var checkpoints: [Int64] = []
    var failure: VaultSyncTransportError?

    func setRoster(_ entries: [VaultRosterEntry]) { roster = entries }
    func setPulled(_ entries: [VaultRemoteLogEntry], cursor: Int64) { pulled = entries; nextCursor = cursor }
    func setFailure(_ error: VaultSyncTransportError?) { failure = error }

    func fetchHealth(origin: URL) async throws -> SyncServerHealth {
        SyncServerHealth(ok: true, protocolVersion: "rightkit-sync-v2/1", maxPushOps: 50, signatureVerify: true)
    }

    func pullRoster(credentials: VaultSyncSessionCredentials, after: Int64) async throws -> [VaultRosterEntry] {
        if let failure { throw failure }
        return roster
    }

    func pullLog(credentials: VaultSyncSessionCredentials, after: Int64, limit: Int) async throws -> (entries: [VaultRemoteLogEntry], nextCursor: Int64) {
        if let failure { throw failure }
        return (pulled, nextCursor)
    }

    func pushLog(credentials: VaultSyncSessionCredentials, mutations: [VaultOfflineMutation]) async throws -> Int64 {
        if let failure { throw failure }
        pushedBatches.append(mutations)
        return max(nextCursor, mutations.map(\.seq).max() ?? nextCursor)
    }

    func putCheckpoint(credentials: VaultSyncSessionCredentials, cursor: Int64) async throws {
        if let failure { throw failure }
        checkpoints.append(cursor)
    }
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

        // Passkey registration always hands off to host app (Locked Decision 6).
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

    // MARK: 4. Biometric Session Lock Lifecycle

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

    // MARK: 5. Pairing View Model (Commit-Reveal SAS & 3-Attempt Lockout)

    @MainActor
    func testPairingViewModelParsesInvitationRunsSASAndEnforcesAttemptBudget() async throws {
        let slot = String(repeating: "a", count: 32)
        let secret = String(repeating: "b", count: 32)
        let uri = "ward://pair?origin=https://sync.example.com&slot=\(slot)&secret=\(secret)&account=acct-1"
        let parsed = try XCTUnwrap(VaultPairingInvitation.parse(uri))
        XCTAssertEqual(parsed.origin.absoluteString, "https://sync.example.com")
        XCTAssertNil(VaultPairingInvitation.parse("ward://pair?origin=http://evil.example&slot=\(slot)&secret=\(secret)&account=a"))

        let transport = FakePairingTransport()
        let nonceApprover = Array(repeating: UInt8(7), count: 16)
        let offerJSON = #"{"approver":"hub-1","root":"root-1","nonce_approver":[7,7,7,7,7,7,7,7,7,7,7,7,7,7,7,7]}"#
        await transport.enqueue(VaultPairingMessage(n: 1, from: "approver", kind: "offer", body: offerJSON))
        await transport.enqueue(VaultPairingMessage(n: 2, from: "approver", kind: "draft", body: #"{"entry":"enroll"}"#))
        await transport.enqueue(VaultPairingMessage(n: 3, from: "approver", kind: "bundle", body: #"{"device_id":"ios-1","bearer_token":"tok-9"}"#))

        let vm = VaultPairingViewModel(deviceName: "Test iPhone", transport: transport, pollIntervalNanoseconds: 0, maxPollAttempts: 3)
        vm.applyScannedQR(uri)
        await vm.startPairing()

        guard case .compareCode(let expected, let remaining) = vm.step else {
            return XCTFail("expected compareCode step, got \(vm.step)")
        }
        XCTAssertEqual(expected.count, 6)
        XCTAssertEqual(remaining, 3)

        // One wrong code decrements remaining attempts.
        let wrong = expected == "000000" ? "111111" : "000000"
        vm.typedVerificationCode = wrong
        let firstTry = await vm.confirmVerificationCode()
        XCTAssertNil(firstTry)
        XCTAssertEqual(vm.step, .compareCode(expectedCode: expected, remainingAttempts: 2))

        // Correct code completes pairing and deletes the mailbox.
        vm.typedVerificationCode = expected
        let confirmed = await vm.confirmVerificationCode()
        let paired = try XCTUnwrap(confirmed)
        XCTAssertEqual(paired.deviceID, "ios-1")
        XCTAssertEqual(paired.rootDeviceID, "root-1")
        let deletedCount = await transport.deleted
        XCTAssertEqual(deletedCount, 1)
        _ = nonceApprover
    }

    // MARK: 6. Recovery Code Canonicalization & Flow

    @MainActor
    func testRecoveryCodeCanonicalizesAndCompletesCleanDeviceRecovery() async throws {
        let generated = RecoveryCodeParser.generateCode()
        XCTAssertTrue(generated.hasPrefix("RPR1-"))
        let noisy = generated.lowercased().replacingOccurrences(of: "-", with: " ")
        let canonical = try RecoveryCodeParser.canonicalize(noisy)
        XCTAssertTrue(canonical.hasPrefix("RPR1"))

        let identity = try RecoveryCodeParser.derive(code: generated, account: "alice@example.com")
        XCTAssertEqual(identity.lookupHex.count, 64)
        XCTAssertEqual(identity.verifierHex.count, 64)
        let sigHex = try identity.signProof(message: "aud|chal")
        XCTAssertEqual(sigHex.count, 128)

        let transport = FakeRecoveryTransport()
        let vm = VaultRecoveryViewModel(deviceName: "Fresh iPhone", transport: transport)
        vm.serverOriginInput = "https://sync.example.com"
        vm.accountID = "alice@example.com"
        vm.recoveryCodeInput = generated
        XCTAssertTrue(vm.canStartRecovery)

        let recovered = await vm.startRecovery()
        let result = try XCTUnwrap(recovered)
        XCTAssertEqual(result.generation, 4)
        XCTAssertTrue(result.newRecoveryCode.hasPrefix("RPR1-"))
        XCTAssertNotEqual(result.newRecoveryCode, generated)
        let rotatedVerifier = await transport.enrolledNewVerifier
        XCTAssertEqual(rotatedVerifier?.count, 64)
    }

    // MARK: 7. Sync + Offline Queue + Conflict + Revocation

    @MainActor
    func testSyncControllerHandlesOfflineQueueConflictResolutionAndRevocation() async throws {
        let dir = try makeTempDir()
        let vaultURL = dir.appendingPathComponent("vault.rkpv")
        let queueURL = dir.appendingPathComponent("queue.json")
        try Data([5]).write(to: vaultURL)

        let keys = MockChooserKeyStore()
        let store = RecordingIdentityStore()
        let library = FullFakeVaultLibrary()
        let host = ProviderSyncHost(vaultURL: vaultURL, rootKeys: keys, store: store) { url, keyReader in
            VaultCopyIdentitySource(library: library, vaultURL: url, rootKey: keyReader)
        }

        let transport = FakeSyncTransport()
        let controller = VaultSyncController(
            transport: transport,
            queueStore: VaultOfflineQueueStore(fileURL: queueURL),
            syncHost: host,
            vaultURL: vaultURL
        )
        controller.configure(credentials: VaultSyncSessionCredentials(
            origin: URL(string: "https://sync.example.com")!,
            accountID: "acct-1",
            deviceID: "ios-1",
            bearerToken: "tok"
        ))

        // Queue offline mutation while remote device edits same record -> conflict detected.
        controller.enqueue(VaultOfflineMutation(recordID: "rec-1", seq: 11, prevHash: "h10", opCiphertextBase64: "bG9jYWw="))
        await transport.setPulled([
            VaultRemoteLogEntry(seq: 11, deviceID: "mac-1", recordID: "rec-1", opCiphertextBase64: "cmVtb3Rl")
        ], cursor: 11)

        let conflictStatus = await controller.syncNow(activeRootKey: Data(repeating: 0x11, count: 32))
        XCTAssertEqual(conflictStatus, .conflict(count: 1))
        XCTAssertEqual(controller.conflicts.count, 1)

        // Resolve accepting remote -> removes conflicting local mutation.
        controller.resolveConflict(id: controller.conflicts[0].id, resolution: .keepRemote)
        XCTAssertTrue(controller.conflicts.isEmpty)
        XCTAssertTrue(controller.pendingMutations.isEmpty)

        // Revocation in roster clears local store and ASCredentialIdentityStore.
        await transport.setRoster([VaultRosterEntry(seq: 12, deviceID: "ios-1", action: "revoke")])
        let revokedStatus = await controller.syncNow(activeRootKey: Data(repeating: 0x11, count: 32))
        XCTAssertEqual(revokedStatus, .revoked)
        let clearCount = await store.clears
        XCTAssertEqual(clearCount, 1)
    }

    // MARK: 8. Vault Browser & Generator View Models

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
        let created = try await browser.createPasskey(VaultPasskeyDraft(rpID: "example.com", userName: "alice"))
        XCTAssertEqual(created.credentialID, Data([1, 2, 3]))

        // Generator delegates to Rust FFI library.
        let generator = VaultPasswordGeneratorViewModel(library: library)
        generator.generate()
        XCTAssertEqual(generator.generatedPassword, "Synthetic!Gen99")
    }
}
#endif
