import XCTest
@testable import RightKitLLM

final class TranscriptTextTests: XCTestCase {
    func testDecodesExistingTextRules() throws {
        let json = """
        {"vocabulary":["RightKit"],"snippets":[{"id":"11111111-1111-1111-1111-111111111111","trigger":"sig","replacement":"Regards"}]}
        """
        let rules = try JSONDecoder().decode(UserTextRules.self, from: Data(json.utf8))
        XCTAssertEqual(UserTextRuleApplier.apply("sig from rightkit", rules: rules), "Regards from RightKit")
    }

    func testModesKeepTheirPersistedNamesAndBehaviour() {
        XCTAssertEqual(TranscriptPolishMode.allCases.map(\.rawValue), ["raw", "clean", "command", "polish"])
        XCTAssertEqual(TranscriptPolisher.apply(" um  okay ", mode: .raw), " um  okay ")
        XCTAssertEqual(TranscriptPolisher.apply("hello comma world", mode: .clean), "Hello, world.")
    }

    func testEmptyKeyNeverReachesAProvider() async {
        let client = TranscriptPolishClient(
            userAgent: "test", outputGuard: PolishOutputGuard(envelopeSchemaPrefix: "schema:x", envelopeMarkers: [])
        )
        do {
            _ = try await client.polish("text", systemPrompt: "s", userPrompt: { $0 }, credentials: [])
            XCTFail("expected noProviderKey")
        } catch {
            XCTAssertEqual(error as? TranscriptPolishError, .noProviderKey)
        }
    }
}
