import CryptoKit
import XCTest
@testable import RightKitVaultProvider

// Synthetic data only. The checks run with `swift test` on a Mac.

final class EncodingTests: XCTestCase {
    func testBase64URLRoundTripsAndRefusesPaddingAndOtherAlphabets() {
        let data = Data([0xfb, 0xff, 0x01, 0x02])
        let text = Base64URL.encode(data)
        XCTAssertEqual(text, "-_8BAg")
        XCTAssertEqual(Base64URL.decode(text), data)
        XCTAssertNil(Base64URL.decode("-_8BAg=="))
        XCTAssertNil(Base64URL.decode("+/8BAg"))
        XCTAssertNil(Base64URL.decode("a"))
        XCTAssertNil(Base64URL.decode("ab cd"))
    }

    func testAttestationObjectIsCanonicalNoneAttestation() {
        let authData = Data(repeating: 0xAB, count: 164)
        let object = [UInt8](AttestationObject.none(authenticatorData: authData))
        XCTAssertEqual(Array(object.prefix(1)), [0xA3])
        XCTAssertEqual(Array(object[1..<5]), [0x63] + Array("fmt".utf8))
        XCTAssertEqual(Array(object[5..<10]), [0x64] + Array("none".utf8))
        XCTAssertEqual(Array(object[10..<18]), [0x67] + Array("attStmt".utf8))
        XCTAssertEqual(object[18], 0xA0)
        XCTAssertEqual(Array(object[19..<28]), [0x68] + Array("authData".utf8))
        XCTAssertEqual(Array(object[28..<30]), [0x58, 164])
        XCTAssertEqual(Array(object[30...]), [UInt8](authData))
    }

    func testServiceIdentifiersKeepThePortAndNothingElse() {
        XCTAssertEqual(ServiceIdentifierValue(origin: "https://Example.com"),
                       ServiceIdentifierValue(kind: .domain, identifier: "example.com"))
        XCTAssertEqual(ServiceIdentifierValue(origin: "https://example.com:8443"),
                       ServiceIdentifierValue(kind: .url, identifier: "https://example.com:8443"))
        XCTAssertNil(ServiceIdentifierValue(origin: "http://example.com"))
        XCTAssertNil(ServiceIdentifierValue(origin: "https://user@example.com"))
        XCTAssertEqual(ServiceIdentifierValue(kind: .domain, identifier: "example.com").expectedURL, "https://example.com")
        XCTAssertEqual(ServiceOrigin.normalize("https://Example.com/login?next=/"), "https://example.com")
        XCTAssertEqual(ServiceOrigin.normalize("https://example.com:8443/x"), "https://example.com:8443")
        XCTAssertNil(ServiceOrigin.normalize("http://example.com"))
        XCTAssertNil(ServiceOrigin.normalize("example.com"))
    }

    func testIdentityListingDecodesAndOnlyFillablePasskeysBecomeRecords() throws {
        let json = """
        {"version":1,
         "passwords":[{"record_id":"item_1","title":"Example","user":"alice@example.com",
                       "origins":["https://example.com","https://example.com:8443"]}],
         "passkeys":[{"record_id":"item_2","rp_id":"example.com","user_name":"alice","user_display_name":"Alice",
                      "credential_id":"AQIDBAUGBwgJCgsMDQ4PEA","user_handle":"CQkJCQkJCQkJCQkJCQkJCQ","fillable":true},
                     {"record_id":"item_3","rp_id":"bound.example.org","user_name":"alice","user_display_name":"Alice",
                      "credential_id":"AQIDBAUGBwgJCgsMDQ4PEA","user_handle":"CQkJCQkJCQkJCQkJCQkJCQ","fillable":false}]}
        """
        let listing = try VaultIdentities.decode(Data(json.utf8))
        let records = IdentityRecord.records(from: listing)
        XCTAssertEqual(records.count, 3)
        XCTAssertTrue(records.contains(.password(recordID: "item_1",
                                                 service: ServiceIdentifierValue(kind: .url, identifier: "https://example.com:8443"),
                                                 user: "alice@example.com")))
        XCTAssertThrowsError(try VaultIdentities.decode(Data(#"{"version":2,"passwords":[],"passkeys":[]}"#.utf8)))
    }
}

// MARK: Identity-store sync

private actor RecordingStore: IdentityStoreClient {
    var enabled = true
    var failClear = false
    var replaced: [[IdentityRecord]] = []
    var clears = 0

    func setEnabled(_ value: Bool) { enabled = value }
    func setFailClear(_ value: Bool) { failClear = value }
    func isEnabled() async -> Bool { enabled }
    func replaceAll(_ records: [IdentityRecord]) async throws { replaced.append(records) }
    func removeAll() async throws {
        if failClear { throw ProviderError.failed("x") }
        clears += 1
    }
    func remove(_ records: [IdentityRecord]) async throws {}
}

private struct FixedSource: IdentitySource {
    let result: Result<[IdentityRecord], ProviderError>
    func identities() async throws -> [IdentityRecord] { try result.get() }
}

final class IdentitySyncTests: XCTestCase {
    private let record = IdentityRecord.password(
        recordID: "item_1", service: ServiceIdentifierValue(kind: .domain, identifier: "example.com"), user: "alice")

    func testThePlanTable() {
        for trigger in [IdentitySyncTrigger.appLaunch, .unlocked, .saved, .deleted, .synced] {
            XCTAssertEqual(IdentitySyncPlan.action(for: trigger, policy: .onSignOutOnly), .replace)
        }
        XCTAssertEqual(IdentitySyncPlan.action(for: .locked, policy: .onSignOutOnly), .none)
        XCTAssertEqual(IdentitySyncPlan.action(for: .locked, policy: .onEveryLock), .clear)
        for trigger in [IdentitySyncTrigger.signedOut, .vaultRemoved, .rootKeyInvalidated] {
            XCTAssertEqual(IdentitySyncPlan.action(for: trigger, policy: .onSignOutOnly), .clear)
        }
    }

    func testUnlockReplacesAndAnUnchangedListingIsNotWrittenAgain() async {
        let store = RecordingStore()
        let sync = IdentitySyncCoordinator(source: FixedSource(result: .success([record])), store: store)
        let first = await sync.handle(.unlocked)
        let second = await sync.handle(.saved)
        XCTAssertEqual(first, .replaced(count: 1))
        XCTAssertEqual(second, .unchanged)
        let writes = await store.replaced.count
        XCTAssertEqual(writes, 1)
    }

    func testAnUnreadableSourceLeavesTheStoreAlone() async {
        let store = RecordingStore()
        let sync = IdentitySyncCoordinator(source: FixedSource(result: .failure(.needsApp(.notEnrolled))), store: store)
        let outcome = await sync.handle(.saved)
        XCTAssertEqual(outcome, .skipped("source cannot be read"))
        let writes = await store.replaced.count
        let clears = await store.clears
        XCTAssertEqual(writes, 0)
        XCTAssertEqual(clears, 0)
    }

    func testNothingIsWrittenWhileTheExtensionIsSwitchedOff() async {
        let store = RecordingStore()
        await store.setEnabled(false)
        let sync = IdentitySyncCoordinator(source: FixedSource(result: .success([record])), store: store)
        let outcome = await sync.handle(.unlocked)
        XCTAssertEqual(outcome, .skipped("extension is switched off"))
    }

    func testLockClearsOnlyUnderTheStrictPolicyAndAFailedClearIsReported() async {
        let keep = RecordingStore()
        let lenient = IdentitySyncCoordinator(source: FixedSource(result: .success([record])), store: keep)
        _ = await lenient.handle(.locked)
        let keptClears = await keep.clears
        XCTAssertEqual(keptClears, 0)

        let strictStore = RecordingStore()
        let strict = IdentitySyncCoordinator(source: FixedSource(result: .success([record])), store: strictStore,
                                             clearPolicy: .onEveryLock)
        let cleared = await strict.handle(.locked)
        XCTAssertEqual(cleared, .cleared)

        await strictStore.setFailClear(true)
        let failed = await strict.handle(.signedOut)
        XCTAssertEqual(failed, .failed("clear did not complete"))
    }
}

// MARK: Verification of answers

private func authenticatorData(rpID: String, flags: UInt8, counter: UInt32 = 0, attested: Data? = nil) -> Data {
    var data = Data(SHA256.hash(data: Data(rpID.utf8)))
    data.append(flags)
    data.append(contentsOf: [UInt8(counter >> 24), UInt8((counter >> 16) & 0xFF), UInt8((counter >> 8) & 0xFF), UInt8(counter & 0xFF)])
    if let id = attested {
        data.append(Data(count: 16))
        data.append(contentsOf: [UInt8(id.count >> 8), UInt8(id.count & 0xFF)])
        data.append(id)
        data.append(Data([0xA5, 0x01, 0x02]))
    }
    return data
}

private let credentialID = Data(repeating: 0x11, count: 32)
private let userHandle = Data(repeating: 0x09, count: 16)
private let der = Data([0x30, 0x44]) + Data(repeating: 0x01, count: 68)

final class VerificationTests: XCTestCase {
    private func request(rp: String = "example.com") -> PasskeyAssertRequest {
        PasskeyAssertRequest(rpID: rp, clientDataHash: Data(repeating: 7, count: 32), credentialID: credentialID,
                             expectedUserHandle: userHandle)
    }

    private func assertion(rp: String = "example.com", flags: UInt8 = 0x0D, id: Data = credentialID,
                           handle: Data = userHandle, signature: Data = der) -> PasskeyAssertion {
        PasskeyAssertion(credentialID: id, authenticatorData: authenticatorData(rpID: rp, flags: flags),
                         signature: signature, userHandle: handle)
    }

    func testAGoodAssertionPasses() {
        XCTAssertNoThrow(try AssertionCheck.verify(assertion(), for: request()))
    }

    func testAnAssertionThatLooksRightButIsNotForThisRequestIsRefused() {
        let asked = request()
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(rp: "other.example.net"), for: asked), "another relying party")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(flags: 0x01), for: asked), "presence without verification")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(flags: 0x4D), for: asked), "attested flag on an assertion")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(id: Data(repeating: 0x22, count: 32)), for: asked), "another credential")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(handle: Data(repeating: 1, count: 16)), for: asked), "another user")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(signature: Data([0x31, 0x44]) + Data(count: 68)), for: asked), "not DER")
        XCTAssertThrowsError(try AssertionCheck.verify(assertion(signature: Data(repeating: 0x30, count: 80)), for: asked), "too long")
    }

    func testARegistrationMustNameTheCredentialItCarries() {
        let asked = PasskeyRegistrationRequest(rpID: "example.com", clientDataHash: Data(repeating: 7, count: 32),
                                               userName: "alice", userHandle: userHandle, supportedAlgorithms: [-7])
        let good = authenticatorData(rpID: "example.com", flags: 0x4D, attested: credentialID)
        let registration = PasskeyRegistration(credentialID: credentialID, attestationObject: AttestationObject.none(authenticatorData: good))
        XCTAssertNoThrow(try AssertionCheck.verify(registration, authenticatorData: good, for: asked))
        let other = PasskeyRegistration(credentialID: Data(repeating: 0x22, count: 32), attestationObject: Data())
        XCTAssertThrowsError(try AssertionCheck.verify(other, authenticatorData: good, for: asked))
        let noAttested = authenticatorData(rpID: "example.com", flags: 0x0D)
        XCTAssertThrowsError(try AssertionCheck.verify(registration, authenticatorData: noAttested, for: asked))
    }

    func testAnAAGUIDThatIsNotZeroIsNotReleased() {
        let asked = PasskeyRegistrationRequest(rpID: "example.com", clientDataHash: Data(repeating: 7, count: 32),
                                               userName: "alice", userHandle: userHandle, supportedAlgorithms: [-7])
        var good = authenticatorData(rpID: "example.com", flags: 0x4D, attested: credentialID)
        good[37] = 0x01
        let registration = PasskeyRegistration(credentialID: credentialID, attestationObject: Data())
        XCTAssertThrowsError(try AssertionCheck.verify(registration, authenticatorData: good, for: asked))
    }
}

// MARK: Engine backend and fallback

private final class ScriptedTransport: PasskeyEngineTransport, @unchecked Sendable {
    var unlocked = true
    var statusMethod = "vault.passkey.status"
    var failure: EngineTransportFailure?
    var answer: [String: Any] = [:]
    private(set) var methods: [String] = []
    private(set) var lastParams: [String: Any] = [:]

    func call(method: String, params: Data) async throws -> Data {
        methods.append(method)
        if let failure { throw failure }
        if method == statusMethod { return try JSONSerialization.data(withJSONObject: ["unlocked": unlocked]) }
        lastParams = (try? JSONSerialization.jsonObject(with: params) as? [String: Any]) ?? [:]
        return try JSONSerialization.data(withJSONObject: answer)
    }
}

private final class CountingVerifier: UserVerifier, @unchecked Sendable {
    private(set) var calls = 0
    var error: ProviderError?
    func verify(reason: String) async throws {
        calls += 1
        if let error { throw error }
    }
}

final class EngineBackendTests: XCTestCase {
    private func asked() -> PasskeyAssertRequest {
        PasskeyAssertRequest(rpID: "example.com", clientDataHash: Data(repeating: 7, count: 32), credentialID: credentialID,
                             expectedUserHandle: userHandle)
    }

    func testAssertionSendsVerificationOnlyAfterThePersonWasVerified() async throws {
        let transport = ScriptedTransport()
        transport.answer = [
            "credential_id": Base64URL.encode(credentialID),
            "authenticator_data": Base64URL.encode(authenticatorData(rpID: "example.com", flags: 0x0D)),
            "signature": Base64URL.encode(der),
            "user_handle": Base64URL.encode(userHandle),
        ]
        let verifier = CountingVerifier()
        let backend = VerifiedBackend(EnginePasskeyBackend(transport: transport, verifier: verifier))
        let assertion = try await backend.assertPasskey(asked())
        XCTAssertEqual(assertion.credentialID, credentialID)
        XCTAssertEqual(verifier.calls, 1)
        XCTAssertEqual(transport.lastParams["user_proof"] as? String, "verification")
        XCTAssertEqual(transport.methods, ["vault.passkey.status", "vault.passkey.get"])
    }

    func testTheConfiguredMethodNamesAreUsed() async throws {
        let transport = ScriptedTransport()
        transport.statusMethod = "host.status"
        transport.answer = [
            "credential_id": Base64URL.encode(credentialID),
            "authenticator_data": Base64URL.encode(authenticatorData(rpID: "example.com", flags: 0x0D)),
            "signature": Base64URL.encode(der),
            "user_handle": Base64URL.encode(userHandle),
        ]
        let configuration = EnginePasskeyConfiguration(statusMethod: "host.status", getMethod: "host.get")
        let backend = EnginePasskeyBackend(configuration: configuration, transport: transport, verifier: CountingVerifier())
        _ = try await backend.assertPasskey(asked())
        XCTAssertEqual(transport.methods, ["host.status", "host.get"])
    }

    func testAnEngineThatAnswersForAnotherRelyingPartyIsNotReleased() async {
        let transport = ScriptedTransport()
        transport.answer = [
            "credential_id": Base64URL.encode(credentialID),
            "authenticator_data": Base64URL.encode(authenticatorData(rpID: "evil.example.net", flags: 0x0D)),
            "signature": Base64URL.encode(der),
            "user_handle": Base64URL.encode(userHandle),
        ]
        let backend = VerifiedBackend(EnginePasskeyBackend(transport: transport, verifier: CountingVerifier()))
        do {
            _ = try await backend.assertPasskey(asked())
            XCTFail("must be refused")
        } catch let error as ProviderError {
            guard case .refused = error else { return XCTFail("expected a refusal, got \(error)") }
        } catch {
            XCTFail("unexpected error \(error)")
        }
    }

    func testALockedEngineIsUnavailableAndNobodyIsPromptedFirst() async {
        let transport = ScriptedTransport()
        transport.unlocked = false
        let verifier = CountingVerifier()
        let backend = EnginePasskeyBackend(transport: transport, verifier: verifier)
        do {
            _ = try await backend.assertPasskey(asked())
            XCTFail("must not answer")
        } catch {
            XCTAssertEqual(error as? ProviderError, .unavailable)
        }
        XCTAssertEqual(verifier.calls, 0)
    }

    private func registrationRequest(algorithms: [Int] = [-7]) -> PasskeyRegistrationRequest {
        PasskeyRegistrationRequest(rpID: "example.com", clientDataHash: Data(repeating: 7, count: 32), userName: "alice",
                                   userHandle: userHandle, supportedAlgorithms: algorithms)
    }

    private func register(rp: String, attested: Data) async throws -> PasskeyRegistration {
        let transport = ScriptedTransport()
        transport.answer = [
            "credential_id": Base64URL.encode(credentialID),
            "authenticator_data": Base64URL.encode(authenticatorData(rpID: rp, flags: 0x45, attested: attested)),
        ]
        return try await EnginePasskeyBackend(transport: transport, verifier: CountingVerifier())
            .registerPasskey(registrationRequest())
    }

    func testARegistrationForThisRequestIsReleased() async throws {
        let registration = try await register(rp: "example.com", attested: credentialID)
        XCTAssertEqual(registration.credentialID, credentialID)
    }

    func testARegistrationForAnotherRelyingPartyIsRefused() async {
        do {
            _ = try await register(rp: "other.example.net", attested: credentialID)
            XCTFail("must be refused")
        } catch {
            XCTAssertEqual(error as? ProviderError, .refused("authenticator data is for another relying party"))
        }
    }

    func testARegistrationWithADifferentAttestedCredentialIsRefused() async {
        do {
            _ = try await register(rp: "example.com", attested: Data(repeating: 0x22, count: 32))
            XCTFail("must be refused")
        } catch {
            XCTAssertEqual(error as? ProviderError, .refused("registration names another credential"))
        }
    }

    func testAlgorithmsWithoutES256AreRefusedBeforeTheVerifierIsPrompted() async {
        let transport = ScriptedTransport()
        let verifier = CountingVerifier()
        let backend = EnginePasskeyBackend(transport: transport, verifier: verifier)
        do {
            _ = try await backend.registerPasskey(registrationRequest(algorithms: [-257, -8]))
            XCTFail("must be refused")
        } catch {
            XCTAssertEqual(error as? ProviderError, .refused("relying party does not accept ES256"))
        }
        XCTAssertEqual(verifier.calls, 0)
        XCTAssertEqual(transport.methods, [])
    }

    func testTheEngineErrorTableIsFixed() {
        XCTAssertEqual(EnginePasskeyBackend.classify(.service(code: "locked")), .unavailable)
        XCTAssertEqual(EnginePasskeyBackend.classify(.unreachable), .unavailable)
        XCTAssertEqual(EnginePasskeyBackend.classify(.service(code: "no_credential")), .recordNotFound)
        for code in ["denied", "forbidden", "request_not_allowed", "unauthenticated", "invalid", "credential_excluded", "surprise"] {
            XCTAssertEqual(EnginePasskeyBackend.classify(.service(code: code)), .refused(code))
        }
        if case .refused = EnginePasskeyBackend.classify(.hostNotVerified) {} else { XCTFail("an impostor is a refusal") }
    }

    func testARefusalOnTheFirstPathIsNeverRetriedOnTheSecond() async {
        struct Refusing: CredentialBackend {
            let error: ProviderError
            func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill { throw error }
            func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion { throw error }
            func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration { throw error }
            func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] { throw error }
        }
        final class Answering: CredentialBackend, @unchecked Sendable {
            private(set) var asked = 0
            func fillPassword(_ request: PasswordFillRequest) async throws -> PasswordFill {
                asked += 1
                return PasswordFill(user: "alice", password: "synthetic")
            }
            func assertPasskey(_ request: PasskeyAssertRequest) async throws -> PasskeyAssertion { throw ProviderError.unavailable }
            func registerPasskey(_ request: PasskeyRegistrationRequest) async throws -> PasskeyRegistration { throw ProviderError.unavailable }
            func passwordCandidates(forServiceURLs serviceURLs: [String]) async throws -> [PasswordIdentityRecord] { [] }
        }
        let request = PasswordFillRequest(recordID: "item_1", serviceURL: "https://example.com", expectedUser: "alice")

        let second = Answering()
        let refused = FallbackBackend(primary: Refusing(error: .refused("origin")), fallback: second)
        do { _ = try await refused.fillPassword(request); XCTFail("must refuse") } catch {
            XCTAssertEqual(error as? ProviderError, .refused("origin"))
        }
        XCTAssertEqual(second.asked, 0)

        let unavailable = FallbackBackend(primary: Refusing(error: .unavailable), fallback: second)
        let fill = try? await unavailable.fillPassword(request)
        XCTAssertEqual(fill?.user, "alice")
        XCTAssertEqual(second.asked, 1)
    }
}
