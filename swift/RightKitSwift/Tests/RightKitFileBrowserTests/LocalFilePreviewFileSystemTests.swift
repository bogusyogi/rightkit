import XCTest
@testable import RightKitFileBrowser

final class LocalFilePreviewFileSystemTests: XCTestCase {
    private var scratch: URL!

    override func setUpWithError() throws {
        scratch = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(
            at: scratch.appendingPathComponent("root"), withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: scratch)
    }

    private var root: String { scratch.appendingPathComponent("root").path }

    private func fileSystem() -> LocalFilePreviewFileSystem {
        LocalFilePreviewFileSystem(storageURL: scratch.appendingPathComponent("cache.json"))
    }

    func testStaleWriteIsRefused() async throws {
        try Data("one".utf8).write(to: scratch.appendingPathComponent("root/a.txt"))
        let files = fileSystem()
        let read = try await files.readFile(rootPath: root, path: "a.txt", fromLine: 1, maxBytes: 100)
        XCTAssertEqual(read.data.fullText, "one")
        try Data("two".utf8).write(to: scratch.appendingPathComponent("root/a.txt"))
        do {
            _ = try await files.writeFile(
                rootPath: root,
                request: FileWriteRequest(path: "a.txt", content: "three", expectedEtag: read.data.etag))
            XCTFail("a stale write must be refused")
        } catch let error as FilePreviewError {
            guard case .staleRevision = error else { return XCTFail("\(error)") }
        }
    }

    func testPathOutsideRootIsRefused() async throws {
        do {
            _ = try await fileSystem().readFile(rootPath: root, path: "../cache.json", fromLine: 1, maxBytes: 100)
            XCTFail("a path outside the root must be refused")
        } catch let error as FilePreviewError {
            XCTAssertEqual(error, .pathOutsideRoot)
        }
    }

    func testObservedRevisionSurvivesReload() async {
        let storage = scratch.appendingPathComponent("observed.json")
        await SaveRevisionCache(storageURL: storage).recordObserved(path: "a", etag: "e", observedAtMs: 7)
        let observed = await SaveRevisionCache(storageURL: storage).observedRevision(path: "a")
        XCTAssertEqual(observed, ObservedFileRevision(path: "a", etag: "e", observedAtMs: 7))
    }

    func testCacheFileStaysUnderTheAppFolder() {
        let url = LocalFilePreviewFileSystem.cacheURL(appFolder: "Host", file: "cache.json")
        XCTAssertTrue(url.path.hasSuffix("/Host/FilePreview/cache.json"))
    }

    func testAFileOverTheLimitIsNotWritten() async throws {
        try Data("one".utf8).write(to: scratch.appendingPathComponent("root/a.txt"))
        let content = String(repeating: "a", count: FilePreviewLimits.fileBytes + 1)
        do {
            _ = try await fileSystem().writeFile(
                rootPath: root, request: FileWriteRequest(path: "a.txt", content: content, expectedEtag: nil))
            XCTFail("a file over the limit must be refused")
        } catch let error as FilePreviewError {
            XCTAssertEqual(error, .fileTooLarge(limit: FilePreviewLimits.fileBytes))
        }
    }
}
