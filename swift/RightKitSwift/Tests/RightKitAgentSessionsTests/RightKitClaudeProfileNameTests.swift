#if os(macOS)
import Foundation
import XCTest

@testable import RightKitAgentSessions

final class RightKitClaudeProfileNameTests: XCTestCase {
    func testAProfileWithoutAnAccountIsNamedByItsSlug() {
        let nowhere = URL(fileURLWithPath: "/nowhere-\(UUID().uuidString)")
        XCTAssertEqual(RightKitClaudeProfile(slug: "work", configDirectory: nowhere).labelledName("Base"), "Base (work)")
    }
}
#endif
