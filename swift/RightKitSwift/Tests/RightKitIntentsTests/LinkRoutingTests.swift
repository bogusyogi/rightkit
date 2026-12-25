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

    func testBuiltLinksParseBack() throws {
        let parser = WorkspaceDeepLinkRouteParser(scheme: "host")
        let routes: [WorkspaceDeepLinkRoute] = [
            .pairing, .sessions, .newSession, .session(id: "a b?c"),
            .localProject(ref: "r"), .localGit(ref: "r"), .localPullRequests(ref: "r"),
        ]
        for route in routes { XCTAssertEqual(parser.parse(parser.url(for: route)), route) }
        XCTAssertEqual(parser.url(for: .newSession), try url("host://new-session"))
        XCTAssertEqual(parser.url(for: .session(id: "a/b")), try url("host://sessions"))
    }

    @MainActor
    func testPendingSessionIsReturnedOnlyWhenListed() async throws {
        let router = PendingDeepLinkRouter(
            parser: WorkspaceDeepLinkRouteParser(scheme: "host"),
            messages: PendingDeepLinkMessages(
                invalidLink: "invalid", sessionUnavailable: { "no \($0)" }, sessionCheckFailed: "failed"))
        router.handle(try url("host://session/a"))
        let listed = await router.resolvePendingSession { ["a"] }
        XCTAssertEqual(listed, "a")
        router.handle(try url("host://session/a"))
        let missing = await router.resolvePendingSession { ["b"] }
        XCTAssertNil(missing)
        XCTAssertEqual(router.errorMessage, "no a")
    }

    @MainActor
    func testARefusedSchemeNeverOpens() async throws {
        struct Remembered: ExternalSchemeConsentStore.Persisting {
            func loadDecisions() -> [String: ExternalSchemeConsentStore.Decision] {
                ["tel": .init(scheme: "tel", choice: .deny), "sms": .init(scheme: "sms", choice: .allow)]
            }

            func saveDecisions(_ decisions: [String: ExternalSchemeConsentStore.Decision]) {}
        }
        let store = ExternalSchemeConsentStore(
            persistence: Remembered(), classifier: ExternalSchemeClassifier(internalSchemes: ["https"]))
        var opened: [String] = []
        for link in ["tel:1", "sms:1", "https://example.com"] {
            await store.open(try url(link), origin: nil) { opened.append($0.absoluteString) }
        }
        XCTAssertEqual(opened, ["sms:1", "https://example.com"])
    }
}
