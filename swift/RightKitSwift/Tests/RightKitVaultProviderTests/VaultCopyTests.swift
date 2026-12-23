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

private final class FakeLibrary: VaultCopyLibrary, @unchecked Sendable {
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
}
