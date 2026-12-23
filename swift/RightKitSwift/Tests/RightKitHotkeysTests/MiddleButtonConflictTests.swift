#if os(macOS)
import XCTest
@testable import RightKitHotkeys

@MainActor
final class MiddleButtonConflictTests: XCTestCase {
    func testKnownUtilitiesAreNamed() {
        XCTAssertEqual(RightKitMiddleButtonConflict.holder(among: ["Finder", "Logi Options+"]), "Logitech Options")
        XCTAssertNil(RightKitMiddleButtonConflict.holder(among: ["Finder"]))
    }

    func testStandDownAndTakeButtonDoNotAsk() {
        let conflict = RightKitMiddleButtonConflict()
        XCTAssertFalse(conflict.allow(.standDown) { _ in XCTFail() })
        XCTAssertTrue(conflict.allow(.takeButton) { _ in XCTFail() })
    }
}
#endif
