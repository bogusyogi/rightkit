#if os(iOS) || os(macOS)
import XCTest
@testable import RightKitAgentLoop

final class OwnerWatchTests: XCTestCase {
    func testOwnerWorkIsReadOnlyInFrontAndUnlocked() {
        XCTAssertTrue(OwnerWatch(active: true, locked: false, computers: []).watching)
        XCTAssertFalse(OwnerWatch(active: true, locked: true, computers: []).watching)
        XCTAssertFalse(OwnerWatch(active: false, locked: false, computers: []).watching)
        XCTAssertNotEqual(
            OwnerWatch(active: true, locked: false, computers: ["a"]),
            OwnerWatch(active: true, locked: false, computers: ["a", "b"]))
    }
}
#endif
