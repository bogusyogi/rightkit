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

    func testIdentifierRoundTripsAPathBelowTheRoot() throws {
        let containment = FileProviderContainment { [root] in root }
        let identifier = try XCTUnwrap(containment.identifier(for: root.appendingPathComponent("a b/c.txt")))
        XCTAssertEqual(identifier.rawValue, "a%20b%2Fc%2Etxt")
        XCTAssertEqual(FileProviderContainment.relativePath(for: identifier), "a b/c.txt")
        XCTAssertEqual(containment.identifier(for: root), .rootContainer)
        XCTAssertNil(containment.identifier(for: root.deletingLastPathComponent()))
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

    func testMissingRootIsNotFound() {
        let containment = FileProviderContainment { nil }
        XCTAssertThrowsError(try containment.resolve(relativePath: ""))
    }
}
