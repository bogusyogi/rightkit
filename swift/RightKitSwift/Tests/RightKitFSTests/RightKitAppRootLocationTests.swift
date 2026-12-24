import XCTest
@testable import RightKitFS

final class RightKitAppRootLocationTests: XCTestCase {
    func testTheSamePathIsAnsweredWhenTheFolderCannotBeMade() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data().write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        XCTAssertEqual(RightKitAppRoot.location(app: "A", in: file).path,
                       file.appendingPathComponent(RightKitAppRoot.suiteDirectory).appendingPathComponent("A").path)
    }
}
