#if os(macOS)
import XCTest
@testable import RightKitAgentSessions

final class DesktopSessionFilesTests: XCTestCase {
    func testOnlyRecordFilesOfTheAccountCount() {
        let account = String(repeating: "a", count: 36)
        let org = String(repeating: "b", count: 36)
        let folder = "/s/\(account)/\(org)"
        XCTAssertTrue(RightKitClaudeDesktopSessionFiles.affectsRecords(
            path: "\(folder)/local_1.json", kind: [], account: account))
        XCTAssertFalse(RightKitClaudeDesktopSessionFiles.affectsRecords(
            path: "\(folder)/other.json", kind: [], account: account))
    }
}
#endif
