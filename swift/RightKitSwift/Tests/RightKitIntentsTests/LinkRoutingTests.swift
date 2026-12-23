import XCTest
@testable import RightKitIntents

final class LinkRoutingTests: XCTestCase {
    private func url(_ text: String) throws -> URL { try XCTUnwrap(URL(string: text)) }

    func testParserTakesOnlyItsScheme() throws {
        let parser = WorkspaceDeepLinkRouteParser(scheme: "host")
        XCTAssertEqual(parser.parse(try url("host://session/abc")), .session(id: "abc"))
        XCTAssertNil(parser.parse(try url("other://session/abc")))
        XCTAssertNil(parser.parse(try url("host://pair?x=1")))
    }

    func testForeignRedirectIsDropped() throws {
        let request = try XCTUnwrap(CallbackURLHandler.parse(
            try url("host://x-callback-url/new-session?x-success=other://done&x-error=host://failed"),
            redirectSchemes: ["host"]))
        XCTAssertNil(request.successURL)
        XCTAssertEqual(request.errorURL, try url("host://failed"))
    }

    func testABuiltCallbackURLReadsBack() throws {
        let built = try XCTUnwrap(CallbackURLHandler.url(
            scheme: "host", action: .openSession, parameters: ["id": "50% a&b=/c"], source: "Shortcuts"))
        let request = try XCTUnwrap(CallbackURLHandler.parse(built, redirectSchemes: []))
        XCTAssertEqual(request.action, .openSession)
        XCTAssertEqual(request.parameters, ["id": "50% a&b=/c"])
        XCTAssertEqual(request.sourceName, "Shortcuts")
        XCTAssertEqual(
            CallbackURLHandler.url(scheme: "host", action: .newSession)?.absoluteString,
            "host://x-callback-url/new-session")
    }

    func testInternalSchemesNeedNoConsent() throws {
        let classifier = ExternalSchemeClassifier(internalSchemes: ["https"])
        XCTAssertFalse(classifier.requiresExternalConsent(try url("https://example.com")))
        XCTAssertTrue(classifier.requiresExternalConsent(try url("tel:1")))
    }
}
