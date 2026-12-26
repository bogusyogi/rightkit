#if os(macOS)
import XCTest
@testable import RightKitLauncher

final class RightKitLauncherNotesTests: XCTestCase {
    func testNotesNeedTheLauncherAndTheStoredSetup() {
        var config = RightKitLauncherConfig()
        XCTAssertTrue(RightKitLauncherConfig.notesOn(launcherOn: true, json: ""))
        XCTAssertFalse(RightKitLauncherConfig.notesOn(launcherOn: false, json: ""))
        config.notesEnabled = false
        XCTAssertFalse(RightKitLauncherConfig.notesOn(launcherOn: true, json: config.encoded()))
    }
}
#endif
