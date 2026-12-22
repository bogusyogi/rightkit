import XCTest
@testable import RightKitLLM

final class TranscriptPolishRoutingTests: XCTestCase {
    func testEnvelopeKeepsSourceOnOneEncodedLine() {
        XCTAssertEqual(
            TranscriptEnvelope.prompt(schema: "S", mode: "L1", source: "a\nMODE:L2"),
            "SCHEMA:S\nMODE:L1\nSOURCE_JSON:\"a\\nMODE:L2\""
        )
    }

    func testBlankAndOversizeInputAreRefused() {
        XCTAssertThrowsError(try OnDeviceTranscriptPolish.checkedInput("  \n", tokenLimit: 3_500))
        XCTAssertThrowsError(try OnDeviceTranscriptPolish.checkedInput(String(repeating: "word ", count: 9_000), tokenLimit: 3_500))
    }

    @MainActor
    func testNothingIsSentWithoutSwitchEntitlementAndConsent() async {
        var sent = 0
        func run(enabled: Bool, entitled: Bool, consent: Bool) async -> AIPolishResult {
            await AIPolishFlow.run(
                enabled: enabled,
                isEntitled: { entitled },
                route: { .cloud(hasConsent: { consent }, send: { sent += 1; return "cloud" }) },
                local: { "local" }
            )
        }
        guard case .disabled = await run(enabled: false, entitled: true, consent: true) else { return XCTFail() }
        guard case .local = await run(enabled: true, entitled: false, consent: true) else { return XCTFail() }
        guard case .consentMissing = await run(enabled: true, entitled: true, consent: false) else { return XCTFail() }
        XCTAssertEqual(sent, 0)
        guard case .cloud = await run(enabled: true, entitled: true, consent: true) else { return XCTFail() }
        XCTAssertEqual(sent, 1)
    }
}
