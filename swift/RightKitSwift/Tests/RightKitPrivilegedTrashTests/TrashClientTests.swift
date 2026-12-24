#if os(macOS)
import XCTest

@testable import RightKitPrivilegedTrash

final class TrashClientTests: XCTestCase {
    func testRequirementNamesTheTeamAndTheIdentifier() {
        XCTAssertEqual(
            RightKitTrashClient.requirement(teamID: "TEAM123456", identifier: "com.example.helper"),
            "anchor apple generic and certificate leaf[subject.OU] = \"TEAM123456\" and identifier \"com.example.helper\"")
    }
}
#endif
