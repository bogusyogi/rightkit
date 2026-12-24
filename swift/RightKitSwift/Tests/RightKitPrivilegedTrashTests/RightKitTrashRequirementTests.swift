#if os(macOS)
import XCTest
@testable import RightKitPrivilegedTrash

final class RightKitTrashRequirementTests: XCTestCase {
    func testTheClientIsNamedByTeamAndIdentifier() {
        XCTAssertEqual(
            RightKitTrashService.clientRequirement(teamID: "T", identifier: "a.b"),
            #"anchor apple generic and certificate leaf[subject.OU] = "T" and identifier "a.b""#)
    }
}
#endif
