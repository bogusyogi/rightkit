#if os(macOS)
import XCTest
@testable import RightKitPrivilegedTrash

final class TrashPolicyTests: XCTestCase {
    private let policy = RightKitTrashPolicy()

    func testRefusesWhatIsNotAPlainAbsolutePath() {
        XCTAssertEqual(policy.refusal(for: "Applications/X.app"), .notAbsolute)
        XCTAssertEqual(policy.refusal(for: "/Applications/X.app\0"), .notAbsolute)
        XCTAssertEqual(policy.refusal(for: "/Applications/../etc"), .unsafeComponents)
        XCTAssertEqual(policy.refusal(for: "/Applications//X.app"), .unsafeComponents)
        XCTAssertEqual(policy.refusal(for: "/"), .unsafeComponents)
    }

    func testRefusesSystemAndUnlistedLocations() {
        XCTAssertEqual(policy.refusal(for: "/System/Library/Fonts"), .systemLocation)
        XCTAssertEqual(policy.refusal(for: "/Applications/Utilities/Terminal.app"), .systemLocation)
        XCTAssertEqual(policy.refusal(for: "/Applications"), .notInsideApplications)
        XCTAssertEqual(policy.refusal(for: "/Users/someone/file"), .outsideAllowedLocations)
        XCTAssertEqual(policy.refusal(for: "/Library/Extensions/x"), .outsideAllowedLocations)
        XCTAssertEqual(policy.refusal(for: "/Library/Caches"), .outsideAllowedLocations)
        XCTAssertEqual(policy.refusal(for: "/Library/Caches/com.apple.x"), .appleItem)
    }

    func testMovingTheHelperOrAFolderAboveItTakesItAway() {
        let helper = "/Library/PrivilegedHelperTools/com.example.helper"
        XCTAssertTrue(RightKitTrashPolicy.takesAway(helper, moving: helper))
        XCTAssertTrue(RightKitTrashPolicy.takesAway(helper, moving: "/Library/PrivilegedHelperTools"))
        XCTAssertFalse(RightKitTrashPolicy.takesAway(helper, moving: helper + ".plist"))
        XCTAssertFalse(RightKitTrashPolicy.takesAway(helper, moving: "/Library/PrivilegedHelperTools/com.example"))
    }
}
#endif
