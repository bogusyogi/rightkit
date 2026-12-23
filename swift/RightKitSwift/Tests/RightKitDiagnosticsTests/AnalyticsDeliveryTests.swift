import XCTest
@testable import RightKitDiagnostics

final class AnalyticsDeliveryTests: XCTestCase {
    func testAValueIsClaimedOnlyOncePerKey() throws {
        let suite = "once-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        XCTAssertTrue(OnceRecord.claim("launched", key: "k", defaults: defaults))
        XCTAssertFalse(OnceRecord.claim("launched", key: "k", defaults: defaults))
        XCTAssertTrue(OnceRecord.claim("paired", key: "k", defaults: defaults))
        XCTAssertEqual(defaults.stringArray(forKey: "k"), ["launched", "paired"])
    }

    func testRequestIsAJSONPostWithATimeout() throws {
        let url = try XCTUnwrap(URL(string: "https://example.com/events"))
        let request = try XCTUnwrap(JSONEventDelivery.request(["step": "launched"], to: url))
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.timeoutInterval, 10)
        XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertEqual(request.httpBody, Data(#"{"step":"launched"}"#.utf8))
    }

    func testFeedbackBlockRendersEveryField() {
        let block = FeedbackDiagnosticsBlock(
            installId: "i", appVersion: "1", osVersion: "2", deviceModel: "d", connectionCheckSummary: ["a: pass", "b: fail"]
        )
        XCTAssertEqual(
            block.renderedText,
            "Install ID: i\nApp version: 1\nOS version: 2\nDevice model: d\nConnection checks: a: pass, b: fail"
        )
    }
}
