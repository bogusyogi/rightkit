import XCTest
@testable import RightKitToolHosts

final class WebKitRenderBridgeTests: XCTestCase {
    /// WebKit reports the replaced load as cancelled; only that must be waited out.
    func testOnlyACancelledLoadIsWaitedOut() {
        XCTAssertTrue(loadWasReplaced(URLError(.cancelled)))
        XCTAssertFalse(loadWasReplaced(URLError(.cannotFindHost)))
        XCTAssertFalse(loadWasReplaced(NSError(domain: "WebKitErrorDomain", code: NSURLErrorCancelled)))
    }
}
