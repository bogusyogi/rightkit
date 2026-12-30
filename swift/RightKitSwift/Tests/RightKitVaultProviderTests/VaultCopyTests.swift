import Foundation
import XCTest
@testable import RightKitVaultProvider

private final class FakeKeys: RootKeyStore, @unchecked Sendable {
    let protection = RootKeyProtection.biometryCurrentSet
    var present = true
    var reasons: [String] = []
    func store(_ key: Data) throws {}
    func read(reason: String) async throws -> Data {
        reasons.append(reason)
        return Data(repeating: 1, count: 32)
    }
    func exists() -> Bool { present }
    func remove() throws {}
}

private final class FakeLibrary: VaultCopyItemLibrary, @unchecked Sendable {
    var abiFails = false
    var answer = "{}"
    var failure: ProviderError?
    var calls: [String] = []
    var targets: [String] = []

    private func reply(_ name: String) throws -> Data {
        calls.append(name)
        if let failure { throw failure }
        return Data(answer.utf8)
    }

    func checkABI() throws {
        if abiFails { throw ProviderError.failed("abi") }
    }
    func open(path: String, key: Data) throws -> Int {
        calls.append("open")
        return 1
    }
    func close(_ vault: Int) { calls.append("close") }
    func identities(_ vault: Int) throws -> Data { try reply("identities") }
    func passwordFill(_ vault: Int, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data {
        try reply("fill")
    }
    func passkeyAssert(_ vault: Int, rpID: String, clientDataHash: Data, credentialID: Data,
                       userVerified: Bool) throws -> Data {
        try reply("assert \(userVerified)")
    }
    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String,
                   password: String) throws -> Data {
        targets.append(targetJSON)
        return try reply("save")
    }
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String,
                       userVerified: Bool) throws -> Data {
        targets.append(creationJSON)
        return try reply("create \(userVerified)")
    }
    func fillItems(_ vault: Int) throws -> Data { try reply("items") }
    func cardFill(_ vault: Int, recordID: String) throws -> Data { try reply("card") }
    func addressFill(_ vault: Int, recordID: String, addressID: String) throws -> Data { try reply("address") }
    func vaultItems(path: String, key: Data, requestJSON: Data) throws -> Data { try reply("vaultItems") }
    func generatePassword(optionsJSON: String) throws -> Data {
        targets.append(optionsJSON)
        return try reply("generate")
    }
}

/// Fills from the file and the key alone: any call that needs an open vault fails the request.
private final class OneShotLibrary: VaultCopyLibrary, @unchecked Sendable {
    private struct Unexpected: Error {}

    var fills: [String] = []

    func checkABI() throws {}
    func open(path: String, key: Data) throws -> Int { throw Unexpected() }
    func close(_ vault: Int) {}
    func identities(_ vault: Int) throws -> Data { throw Unexpected() }
    func passwordFill(_ vault: Int, recordID: String, serviceURL: String, expectedUser: String?) throws -> Data {
        throw Unexpected()
    }

    func selectedPasswordFill(path: String, key: Data, recordID: String, serviceURL: String,
                              expectedUser: String?) throws -> Data {
        fills.append("\(path) \(key.count) \(recordID) \(serviceURL) \(expectedUser ?? "nil")")
        return Data(#"{"user":"user","password":"synthetic"}"#.utf8)
    }

    func passkeyAssert(_ vault: Int, rpID: String, clientDataHash: Data, credentialID: Data,
                       userVerified: Bool) throws -> Data { throw Unexpected() }
    func saveLogin(path: String, key: Data, targetJSON: String, title: String, username: String,
                   password: String) throws -> Data { throw Unexpected() }
    func createPasskey(path: String, key: Data, callerJSON: String, creationJSON: String,
                       userVerified: Bool) throws -> Data { throw Unexpected() }
}

final class VaultCopyTests: XCTestCase {
    private var vaultURL = URL(fileURLWithPath: "/")
    private let keys = FakeKeys()
    private let library = FakeLibrary()

    override func setUpWithError() throws {
        vaultURL = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data([0]).write(to: vaultURL)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: vaultURL)
    }

    private var backend: VaultCopyBackend<FakeLibrary> {
        VaultCopyBackend(library: library, vaultURL: vaultURL, rootKeys: keys)
    }

    private var writer: VaultWriter<FakeLibrary> {
        VaultWriter(library: library, vaultURL: vaultURL, rootKeys: keys)
    }

    private let request = PasswordFillRequest(recordID: "item_1", serviceURL: "https://example.com", expectedUser: nil)

    private func expectFailure(_ body: () async throws -> Void) async {
        do {
            try await body()
            XCTFail("expected a refusal")
        } catch {}
    }

    private func registration(hashLength: Int = 32, algorithms: [Int] = [-7], user: String = "user") -> PasskeyRegistrationRequest {
        PasskeyRegistrationRequest(rpID: "example.com", clientDataHash: Data(count: hashLength), userName: user,
                                   userHandle: Data([1]), supportedAlgorithms: algorithms)
    }

    func testAFillVerifiesOpensAndCloses() async throws {
        library.answer = #"{"user":"user","password":"synthetic"}"#
        let fill = try await backend.fillPassword(request)
        XCTAssertEqual(fill, PasswordFill(user: "user", password: "synthetic"))
        XCTAssertEqual(library.calls, ["open", "fill", "close"])
        XCTAssertEqual(keys.reasons.count, 1)
    }

    func testALibraryWithItsOwnSelectedFillNeverOpensTheVault() async throws {
        let library = OneShotLibrary()
        let backend = VaultCopyBackend(library: library, vaultURL: vaultURL, rootKeys: keys)
        let fill = try await backend.fillPassword(request)
        XCTAssertEqual(fill, PasswordFill(user: "user", password: "synthetic"))
        XCTAssertEqual(library.fills, ["\(vaultURL.path) 32 item_1 https://example.com nil"])
        XCTAssertEqual(keys.reasons.count, 1)
    }

    func testAFillWithANULIsRefusedBeforeAnyPrompt() async {
        let cut = PasswordFillRequest(recordID: "item_1", serviceURL: "https://example.com\0.other.example", expectedUser: nil)
        await expectFailure { _ = try await self.backend.fillPassword(cut) }
        XCTAssertTrue(keys.reasons.isEmpty)
        XCTAssertTrue(library.calls.isEmpty)
    }

    func testNothingIsPromptedWhenThereIsNothingToOpenOrTheABIDiffers() async {
        keys.present = false
        await expectFailure { _ = try await self.backend.fillPassword(self.request) }
        keys.present = true
        library.abiFails = true
        await expectFailure { _ = try await self.backend.fillPassword(self.request) }
        XCTAssertTrue(keys.reasons.isEmpty)
        XCTAssertTrue(library.calls.isEmpty)
    }

    func testAFailedOrUnreadableAnswerIsRefusedAndTheVaultClosed() async {
        library.answer = "not json"
        await expectFailure { _ = try await self.backend.fillPassword(self.request) }
        library.failure = .recordNotFound
        await expectFailure { _ = try await self.backend.fillPassword(self.request) }
        XCTAssertEqual(library.calls, ["open", "fill", "close", "open", "fill", "close"])
    }

    func testCandidatesKeepOnlyTheWantedOrigins() async throws {
        library.answer = """
        {"version":1,"passkeys":[],
         "passwords":[{"record_id":"a","title":"A","user":"u","origins":["https://example.com"]},
                      {"record_id":"b","title":"B","user":"u","origins":["https://other.example.org"]}]}
        """
        let found = try await backend.passwordCandidates(forServiceURLs: ["https://Example.com/login"])
        XCTAssertEqual(found.map(\.recordID), ["a"])
        let none = try await backend.passwordCandidates(forServiceURLs: ["http://example.com"])
        XCTAssertTrue(none.isEmpty)
        XCTAssertEqual(keys.reasons.count, 1)
    }

    func testASaveCarriesTheVerifiedOriginAndRefusesANUL() async throws {
        let origin = try XCTUnwrap(PlatformVerifiedOrigin(platformReported: "https://example.com"))
        XCTAssertNil(PlatformVerifiedOrigin(platformReported: "http://example.com"))
        library.answer = #"{"id":"item_9"}"#
        await expectFailure {
            _ = try await self.writer.saveLogin(NewLogin(origin: origin, title: "t", username: "u\0", password: "p"))
        }
        XCTAssertTrue(keys.reasons.isEmpty)
        let id = try await writer.saveLogin(NewLogin(origin: origin, title: "t", username: "u", password: "synthetic"))
        XCTAssertEqual(id, "item_9")
        XCTAssertTrue(library.targets[0].contains("\"origin_framework_verified\":true"))
    }

    func testAMalformedPasskeyRequestIsRefusedBeforeAnyPrompt() async throws {
        let origin = try XCTUnwrap(PlatformVerifiedOrigin(platformReported: "https://example.com"))
        for bad in [registration(hashLength: 31), registration(algorithms: [-257]), registration(user: "u\0")] {
            await expectFailure { _ = try await self.writer.createPasskey(bad, verifiedOrigin: origin) }
        }
        XCTAssertTrue(keys.reasons.isEmpty)
        library.answer = #"{"response_json":"{\"id\":\"AQID\",\"response\":{\"attestationObject\":\"BAU\"}}"}"#
        let created = try await writer.createPasskey(registration(), verifiedOrigin: origin)
        XCTAssertEqual(created.credentialID, Data([1, 2, 3]))
        XCTAssertEqual(created.attestationObject, Data([4, 5]))
        XCTAssertEqual(library.calls, ["create true"])
    }

    func testCardAndAddressReadsVerifyOpenAndCloseWithTheHostsWords() async throws {
        let words = VaultCopyReasons(chooseFillItem: "choose", fillCard: "card", fillAddress: "address")
        let reads = VaultCopyBackend(library: library, vaultURL: vaultURL, rootKeys: keys, reasons: words)
        library.answer = #"{"cards":[],"addresses":[]}"#
        let items = try await reads.fillItems()
        XCTAssertTrue(items.cards.isEmpty)
        library.answer = #"{"cardholder":"A","number":"4000","expiry":"12/30","cvc":null}"#
        let card = try await reads.cardFill(recordID: "item_1")
        XCTAssertEqual(card.number, "4000")
        library.answer = """
        {"lines":["1 Road"],"line1":"1 Road","line2":null,"city":"Town","region":"","postal_code":"AB1","country":"GB"}
        """
        let address = try await reads.addressFill(recordID: "item_1", addressID: "a1")
        XCTAssertEqual(address.city, "Town")
        XCTAssertEqual(keys.reasons, ["choose", "card", "address"])
        XCTAssertEqual(library.calls, ["open", "items", "close", "open", "card", "close", "open", "address", "close"])
    }

    func testACardOrAddressReadWithANULIsRefusedBeforeAnyPrompt() async {
        await expectFailure { _ = try await self.backend.cardFill(recordID: "item\u{0}1") }
        await expectFailure { _ = try await self.backend.addressFill(recordID: "item_1", addressID: "a\u{0}") }
        XCTAssertTrue(keys.reasons.isEmpty)
        XCTAssertTrue(library.calls.isEmpty)
    }

    func testAGeneratedPasswordComesFromTheLibraryAfterTheABICheck() throws {
        library.answer = #"{"password":"synthetic"}"#
        XCTAssertEqual(try library.generatePassword(PasswordGenerationOptions(length: 9)), "synthetic")
        XCTAssertEqual(library.targets, [#"{"length":9}"#])
        library.abiFails = true
        XCTAssertThrowsError(try library.generatePassword(PasswordGenerationOptions()))
        XCTAssertEqual(library.calls, ["generate"])
        XCTAssertTrue(keys.reasons.isEmpty)
    }

#if canImport(AuthenticationServices) && canImport(LocalAuthentication)
    @available(iOS 17.0, macOS 14.0, *)
    func testTheExtensionsEnvironmentFillsFromTheCopyAndNeverListsIdentities() async throws {
        let environment = ProviderEnvironment.vaultCopy(library: library, vaultURL: vaultURL, rootKeys: keys,
                                                        reasons: VaultCopyReasons(fillPassword: "fill"),
                                                        identityStore: EnabledStore(), clearPolicy: .onSignOutOnly,
                                                        engine: nil)
        library.answer = #"{"user":"user","password":"synthetic"}"#
        _ = try await environment.backend.fillPassword(request)
        XCTAssertEqual(keys.reasons, ["fill"])
        let sync = try XCTUnwrap(environment.identitySync)
        let outcome = await sync.handle(.appLaunch)
        XCTAssertEqual(outcome, .skipped("source cannot be read"))
        XCTAssertEqual(library.calls, ["open", "fill", "close"])
        XCTAssertEqual(keys.reasons, ["fill"])
    }
#endif
}

private struct EnabledStore: IdentityStoreClient {
    func isEnabled() async -> Bool { true }
    func replaceAll(_ records: [IdentityRecord]) async throws {}
    func removeAll() async throws {}
    func remove(_ records: [IdentityRecord]) async throws {}
}
