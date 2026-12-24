import Foundation
import XCTest
@testable import RightKitAgentClient

final class ArtifactContentLoaderTests: XCTestCase {
    func testThereIsNoLoaderWithoutAWorkspaceAndItReadsSavedContent() throws {
        XCTAssertNil(ArtifactStorageLayout.contentLoader(in: nil, directory: ".data"))
        let workspace = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: workspace) }
        let folder = ArtifactStorageLayout.artifactDirectory(in: workspace, directory: ".data", id: "one")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data("saved".utf8).write(to: ArtifactStorageLayout.contentURL(folder))
        let load = try XCTUnwrap(ArtifactStorageLayout.contentLoader(in: workspace, directory: ".data"))
        let record = ArtifactRecord(
            id: "one", path: "a.md", kind: "markdown", contentHash: "h", shippable: false, producer: "p",
            provenance: "p", trustLabel: "t", createdAt: "", version: 1, updatedAt: "", sessionId: "s")
        XCTAssertEqual(load(record), "saved")
    }
}
