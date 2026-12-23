#if canImport(UIKit) && !os(watchOS)
import XCTest
@testable import RightKitUI

final class AttachmentIngestTests: XCTestCase {
    func testImageDetectionAndSizeFollowTheContent() {
        let image = PendingAttachment(filename: "a.png", contentType: "image/png", data: Data([1, 2, 3]))
        let text = PendingAttachment(filename: "a.txt", contentType: "text/plain", data: Data())
        XCTAssertTrue(image.isImage)
        XCTAssertFalse(text.isImage)
        XCTAssertEqual(image.size, 3)
    }

    func testPreviewFileNameReplacesUnsafeCharactersAndFallsBack() {
        let unsafe = PendingAttachment(filename: "../my file?.txt", contentType: "text/plain", data: Data())
        let empty = PendingAttachment(filename: "", contentType: "text/plain", data: Data())
        XCTAssertEqual(unsafe.previewFileName(fallback: "File"), "..-my-file-.txt")
        XCTAssertEqual(empty.previewFileName(fallback: "File"), "File")
    }

    @MainActor
    func testFileAttachmentReadsBytesAndGuessesTheType() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let attachment = try XCTUnwrap(AttachmentIngestor.fileAttachment(from: url))
        XCTAssertEqual(attachment.contentType, "text/plain")
        XCTAssertEqual(attachment.filename, url.lastPathComponent)
        XCTAssertEqual(attachment.data, Data("hello".utf8))
    }
}
#endif
