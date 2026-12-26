import CoreGraphics
import CoreText
import Foundation
import RightKitStore
import UniformTypeIdentifiers
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import RightKitImportQueue

/// Native share provider -> staged bytes -> durable queue -> retry -> history -> acknowledge.
@MainActor
final class IntakeSurvivalTests: XCTestCase {
    private var root: URL!
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suite = NSTemporaryDirectory() + "rk-intake-\(UUID().uuidString)"
        root = FileManager.default.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try? FileManager.default.removeItem(at: root)
    }

    private var configuration: ShareIntakeConfiguration {
        ShareIntakeConfiguration(groupID: "group.test", rootOverride: root, defaultsOverride: defaults)
    }

    nonisolated private func provider(for source: URL, type: UTType) -> NSItemProvider {
        let provider = NSItemProvider()
        provider.registerFileRepresentation(forTypeIdentifier: type.identifier, fileOptions: [], visibility: .all) { callback in
            callback(source, false, nil)
            return nil
        }
        return provider
    }

    func testAudioPDFImageProvidersSurviveSourceDeletionRelaunchAndRetry() async throws {
        let extractor = ShareItemExtractor(configuration: configuration, accepted: .documentsAndMedia)
        for (type, ext) in [(UTType.audio, "wav"), (.pdf, "pdf"), (.image, "png")] {
            let bytes = Data("isolated \(ext) provider bytes".utf8)
            let source = root.appendingPathComponent("original.\(ext)")
            try bytes.write(to: source)
            let extracted = await extractor.payload(for: provider(for: source, type: type))
            let payload = try XCTUnwrap(extracted)
            XCTAssertNil(payload.text)
            XCTAssertEqual(payload.originalName, source.lastPathComponent)
            let staged = try XCTUnwrap(payload.fileURL.flatMap(URL.init(string:)))
            XCTAssertNotEqual(staged, source)
            try SharedImportQueue(configuration: configuration).enqueue(payload)
            try FileManager.default.removeItem(at: source)
            var pending = try SharedImportQueue(configuration: configuration).pending()
            XCTAssertEqual(pending.map(\.id), [payload.id])
            XCTAssertEqual(try Data(contentsOf: staged), bytes)
            try SharedImportQueue(configuration: configuration).markFailed(payload.id, error: CocoaError(.fileReadUnknown))
            pending = try SharedImportQueue(configuration: configuration).pending()
            XCTAssertNotNil(pending.first?.lastError)
            XCTAssertNotNil(pending.first?.lastAttemptAt)
            XCTAssertEqual(try Data(contentsOf: staged), bytes)
            try SharedImportQueue(configuration: configuration).acknowledge(payload.id)
            XCTAssertTrue(try SharedImportQueue(configuration: configuration).pending().isEmpty)
            XCTAssertEqual(try Data(contentsOf: staged), bytes, "Queue ack does not delete retained imported audio/document")
        }
    }

    func testPDFImageShareImportsReachDurableHistoryAndRetryAfterWriteFailure() async throws {
        let queue = SharedImportQueue(configuration: configuration)
        let extractor = ShareItemExtractor(configuration: configuration, accepted: .documentsAndMedia)
        let text = "Migration test document"
        var documents: [(UTType, String, Data)] = [(.pdf, "pdf", pdf(drawing: text))]
        #if canImport(UIKit)
        // Image text is read only where UIKit exists.
        let rect = CGRect(x: 0, y: 0, width: 1000, height: 200)
        let image = UIGraphicsImageRenderer(size: rect.size).image { context in
            UIColor.white.setFill()
            context.fill(rect)
            (text as NSString).draw(at: CGPoint(x: 30, y: 40), withAttributes: [
                .font: UIFont.systemFont(ofSize: 42), .foregroundColor: UIColor.black,
            ])
        }
        documents.append((.image, "png", try XCTUnwrap(image.pngData())))
        #endif
        let historyURL = root.appendingPathComponent("History.json")
        for (type, ext, bytes) in documents {
            let source = root.appendingPathComponent("document.\(ext)")
            try bytes.write(to: source)
            let extracted = await extractor.payload(for: provider(for: source, type: type))
            let payload = try XCTUnwrap(extracted)
            let staged = try XCTUnwrap(payload.fileURL.flatMap(URL.init(string:)))
            try queue.enqueue(payload)
            try FileManager.default.removeItem(at: source)
            // First run cannot save history. Its staging and identity must survive for a new
            // processor instance to complete later.
            let corrupt = Data("{unreadable history".utf8)
            try corrupt.write(to: historyURL)
            await processor(queue: queue).processPending(into: library(historyURL))
            XCTAssertEqual(try Data(contentsOf: historyURL), corrupt)
            XCTAssertEqual(try queue.pending().map(\.id), [payload.id])
            XCTAssertNotNil(try queue.pending().first?.lastError)
            XCTAssertTrue(FileManager.default.fileExists(atPath: staged.path))
            try Data("[]".utf8).write(to: historyURL)
            await processor(queue: SharedImportQueue(configuration: configuration))
                .processPending(into: library(historyURL))
            let saved = try XCTUnwrap(library(historyURL).all().first { $0.id == payload.id })
            XCTAssertEqual(saved.text.trimmingCharacters(in: .whitespacesAndNewlines), text)
            XCTAssertEqual(saved.source, "share_document")
            XCTAssertEqual(saved.metadata["importState"], "completed")
            XCTAssertTrue(try queue.pending().isEmpty)
            XCTAssertFalse(FileManager.default.fileExists(atPath: staged.path))
        }
    }

    private func pdf(drawing text: String) -> Data {
        let data = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 1000, height: 200)
        guard let consumer = CGDataConsumer(data: data as CFMutableData),
              let context = CGContext(consumer: consumer, mediaBox: &box, nil) else { return Data() }
        let font = CTFontCreateWithName("Helvetica" as CFString, 42, nil)
        let line = CTLineCreateWithAttributedString(NSAttributedString(
            string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font]))
        context.beginPDFPage(nil)
        context.textPosition = CGPoint(x: 30, y: 100)
        CTLineDraw(line, context)
        context.endPDFPage()
        context.closePDF()
        return data as Data
    }

    private func library(_ url: URL) -> TranscriptFileLibrary {
        TranscriptFileLibrary(configuration: TranscriptLibraryConfiguration(
            directory: root, fileName: url.lastPathComponent, audioDirectoryName: "Audio",
            defaultSource: "phone", didMutate: Notification.Name("test.intake.did-mutate"), markdownTitle: "History",
            dedupeDoneKey: "test.intake.dedupe", dedupeSource: "Watch", deviceID: { "this-device" }), fileURL: url)
    }

    private func processor(queue: SharedImportQueue) -> PendingImportProcessor {
        PendingImportProcessor(
            configuration: PendingImportConfiguration(
                textSource: "share_text", audioSource: "share_audio", documentSource: "share_document",
                failureSource: "share_failed", failureTextPrefix: "Import failed: ", stagedPathMarker: "SharedImport"),
            handlers: PendingImportHandlers(
                pending: { try queue.pending() },
                acknowledge: { try queue.acknowledge($0) },
                markFailed: { try queue.markFailed($0, error: $1) },
                importAudio: { $0 },
                transcribe: { _ in throw PendingImportError.unsupportedFile },
                importDocument: { url, id, source, metadata, library in
                    _ = try await DocumentImport.importDocument(
                        from: url, id: id, source: source, metadata: metadata, into: library)
                }))
    }
}
