import XCTest

@testable import RightKitFileBrowser

private struct Listing: FileBrowserListing {
    var activeThread: FilePreviewThread?
    var currentPath = "."
    var entries: [FileTreeEntry] = []
    var treeNextCursor: Int?
    var treeHasMore = false
    var isLoadingTree = false
    var searchQuery = ""
    var searchResults: [FileSearchMatch] = []
    var searchNextCursor: Int?
    var searchHasMore = false
    var isSearching = false
    var errorMessage: String?
}

private struct OpenDocument: FileViewerDocument {
    var filePath: String
    var isLoading = false
    var isSaving = false
    var language = "text"
    var etag = ""
    var totalLines = 0
    var content = ""
    var originalContent = ""
    var revisions: [CachedFileRevision] = []
    var showDiff = false
    var isEditing = false
    var exitEditingAfterSave = false
    var errorMessage: String?
    var conflict: FileSaveConflict?
}

final class FileFlowTests: XCTestCase {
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

    func testOnlyAFirstTreePageReadsAndWritesTheCache() {
        var listing = Listing(activeThread: FilePreviewThread(threadId: "t", cwd: "/w"))
        let first = listing.handle(.loadTree(path: "/w", cursor: nil), unresolvedReference: "none")
        XCTAssertEqual(first.count, 2)
        guard case .readTreeCache? = first.first else { return XCTFail("\(first)") }

        let page = FileTreeResponse(data: [], nextCursor: 200, hasMore: true, total: 201)
        let saved = listing.handle(
            .treeListed(path: "/w", cursor: nil, .success(page)), unresolvedReference: "none")
        guard case .saveTreeCache? = saved.first else { return XCTFail("\(saved)") }

        let next = listing.handle(.loadNextTreePage, unresolvedReference: "none")
        XCTAssertEqual(next.count, 1)
        guard case .listDirectory(_, _, .some(200))? = next.first else { return XCTFail("\(next)") }
        XCTAssertTrue(
            listing.handle(.treeListed(path: "/w", cursor: 200, .success(page)), unresolvedReference: "none")
                .isEmpty)
    }

    func testAnUnresolvedReferenceShowsTheHostsWords() {
        var listing = Listing(activeThread: FilePreviewThread(threadId: "t", cwd: "/w"))
        let response = FileResolveResponse(
            data: FileReferenceResolution(
                resolved: false, ref: "x", path: nil, line: nil, column: nil, rootId: nil))
        XCTAssertTrue(
            listing.handle(.referenceResolved(.success(response)), unresolvedReference: "none").isEmpty)
        XCTAssertEqual(listing.errorMessage, "none")
    }

    func testASaveOverAChangedFileRaisesAConflictAndOverwriteRecordsARevision() async throws {
        let file = scratch.appendingPathComponent("root/a.txt")
        try Data("one".utf8).write(to: file)
        let files = fileSystem()
        let revisionCache = SaveRevisionCache(storageURL: scratch.appendingPathComponent("observed.json"))
        var document = OpenDocument(filePath: "a.txt")

        func send(_ event: FileViewerEvent) async {
            var steps = document.handle(event, rootPath: root, keptCache: { $0 })
            while !steps.isEmpty {
                let answer = await steps.removeFirst().run(on: files, revisionCache: revisionCache)
                steps += document.handle(answer, rootPath: root, keptCache: { $0 })
            }
        }

        await send(.refresh)
        XCTAssertEqual(document.content, "one")

        try Data("two".utf8).write(to: file)
        await send(.contentChanged("three"))
        await send(.saveTapped)
        XCTAssertNotNil(document.conflict)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "two")

        await send(.overwriteAnywayTapped)
        XCTAssertNil(document.conflict)
        XCTAssertEqual(try String(contentsOf: file, encoding: .utf8), "three")
        XCTAssertTrue(document.revisions.contains { $0.content == "three" })
    }

    func testTextTypedWhileASaveRunsIsNotRecordedAsSaved() {
        var document = OpenDocument(filePath: "a.txt")
        document.etag = "e1"
        document.isEditing = true
        _ = document.handle(.contentChanged("two"), rootPath: root, keptCache: { $0 })
        let steps = document.handle(.saveAndExitTapped, rootPath: root, keptCache: { $0 })
        guard case let .write(_, request)? = steps.first else { return XCTFail("\(steps)") }

        _ = document.handle(.contentChanged("two and more"), rootPath: root, keptCache: { $0 })
        let payload = FileWritePayload(path: "a.txt", size: 3, modifiedAt: "t", etag: "e2")
        let after = document.handle(
            .writtenContent(sent: request.content, .success(FileWriteResponse(data: payload))),
            rootPath: root, keptCache: { $0 })

        XCTAssertEqual(document.originalContent, "two")
        XCTAssertTrue(document.isDirty)
        XCTAssertTrue(document.isEditing)
        guard case let .recordSaved(path, etag, content)? = after.first else { return XCTFail("\(after)") }
        XCTAssertEqual(path, "a.txt")
        XCTAssertEqual(etag, "e2")
        XCTAssertEqual(content, "two")
    }
}
