import XCTest
@testable import RightKitAgentClient

final class DaemonTrustModeTests: XCTestCase {
    func testADeviceLinkAnHTTPSAndAPlainRuntimeReadApart() {
        let link = DaemonConfig(base: "\(LinkWire.peerScheme)://peer1", token: "")
        XCTAssertEqual(link.trustMode, .deviceLink)
        XCTAssertEqual(link.trustState, .encrypted)
        XCTAssertEqual(DaemonConfig(base: "https://example.invalid", token: "t").trustMode, .https)
        let plain = DaemonConfig(base: "http://192.0.2.1:7000", token: "t")
        XCTAssertEqual(plain.trustMode, .plainHTTP)
        XCTAssertEqual(plain.trustState, .local)
    }
}
