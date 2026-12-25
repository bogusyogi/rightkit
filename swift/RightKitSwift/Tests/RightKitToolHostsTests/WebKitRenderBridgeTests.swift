import XCTest
@testable import RightKitToolHosts

final class WebKitRenderBridgeTests: XCTestCase {
    /// WebKit reports the replaced load as cancelled; only that must be waited out.
    func testOnlyACancelledLoadIsWaitedOut() {
        XCTAssertTrue(loadWasReplaced(URLError(.cancelled)))
        XCTAssertFalse(loadWasReplaced(URLError(.cannotFindHost)))
        XCTAssertFalse(loadWasReplaced(NSError(domain: "WebKitErrorDomain", code: NSURLErrorCancelled)))
    }

    #if os(iOS)
    @MainActor
    func testATrailingDotNamesTheSameHost() {
        for host in ["localhost.", "a.localhost.", "127.0.0.1."] {
            XCTAssertTrue(WebKitRenderBridge.isLoopback(host), host)
        }
        for host in ["printer.local.", "db.internal.", "10.0.0.5."] {
            XCTAssertTrue(WebKitRenderBridge.isPrivate(host), host)
        }
        XCTAssertFalse(WebKitRenderBridge.isLoopback("example.com."))
        XCTAssertFalse(WebKitRenderBridge.isPrivate("example.com."))
    }
    #endif
}
