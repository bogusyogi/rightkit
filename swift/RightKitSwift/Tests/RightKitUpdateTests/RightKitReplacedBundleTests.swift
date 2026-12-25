#if os(macOS)
import XCTest
@testable import RightKitUpdate

final class RightKitReplacedBundleTests: XCTestCase {
    func testAnotherBuildOnDiskIsAReplacementAndAnUnreadableOneIsNot() throws {
        let app = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).app")
        let contents = app.appendingPathComponent("Contents")
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: app) }
        XCTAssertFalse(MacSwapInstaller.isReplaced(at: app, running: "1+1"))
        let info: NSDictionary = ["CFBundleShortVersionString": "1", "CFBundleVersion": "2"]
        XCTAssertTrue(info.write(to: contents.appendingPathComponent("Info.plist"), atomically: true))
        XCTAssertTrue(MacSwapInstaller.isReplaced(at: app, running: "1+1"))
        XCTAssertFalse(MacSwapInstaller.isReplaced(at: app, running: "1+2"))
    }
}
#endif
