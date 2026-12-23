import FileProvider
import XCTest

@testable import RightKitFileProvider

final class FileProviderContainmentTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: root)
    }

    func testResolveRefusesDotSegmentsAndLinksLeadingOutside() throws {
        let containment = FileProviderContainment { [root] in root }
        XCTAssertThrowsError(try containment.resolve(relativePath: "../x"))
        XCTAssertThrowsError(try containment.resolve(relativePath: "a/./b"))
        try FileManager.default.createSymbolicLink(
            at: root.appendingPathComponent("out"), withDestinationURL: root.deletingLastPathComponent()
        )
        XCTAssertThrowsError(try containment.resolve(relativePath: "out"))
        XCTAssertEqual(try containment.resolve(relativePath: "kept").lastPathComponent, "kept")
    }
}
