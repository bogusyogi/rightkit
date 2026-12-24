import XCTest
@testable import RightKitUI

final class SandboxedHTMLPolicyTests: XCTestCase {
    func testOnlyTheGivenDocumentMayBeShown() {
        XCTAssertTrue(SandboxedHTMLPolicy.allows(URL(string: "about:blank")))
        XCTAssertTrue(SandboxedHTMLPolicy.allows(URL(string: "about:srcdoc")))
        XCTAssertTrue(SandboxedHTMLPolicy.allows(URL(string: "about:blank#x")))
        for remote in ["https://example.com/?secret=1", "http://10.0.0.1/", "data:text/html,x", "file:///etc/hosts", "app-settings:"] {
            XCTAssertFalse(SandboxedHTMLPolicy.allows(URL(string: remote)), remote)
        }
        XCTAssertFalse(SandboxedHTMLPolicy.allows(nil))
    }
}
