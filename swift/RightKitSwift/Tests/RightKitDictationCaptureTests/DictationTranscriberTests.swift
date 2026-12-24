#if !os(watchOS)
import Foundation
import os
import XCTest
import RightKitSpeech
@testable import RightKitDictationCapture

private enum Choice: String, SpeechCatalogModel {
    case only

    static var defaultModel: Choice { .only }
    static var selectedDefaultsKey: String { "rightkit.test.transcriber.model" }
    static var freeBackendPrefix: String { "parakeet" }
    static var retiredCatalog: [ModelArtifactSpec] { [] }
    var displayName: String { rawValue }
    var spec: ModelArtifactSpec {
        ModelArtifactSpec(
            id: rawValue, backend: "parakeet", platform: "p", route: "/r", directoryName: rawValue,
            expectedSHA256: "00")
    }
}

private final class Reads: @unchecked Sendable {
    private let lock = NSLock()
    private var total = 0
    var count: Int { lock.lock(); defer { lock.unlock() }; return total }
    func add() { lock.lock(); total += 1; lock.unlock() }
}

final class DictationTranscriberTests: XCTestCase {
    func testTheModelIsRequiredBeforeTheVocabularyIsReadAndTheDecodeFailureIsWrapped() async throws {
        let folder = "rightkit-transcriber-\(UUID().uuidString)"
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let root = support.appendingPathComponent(folder, isDirectory: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let reads = Reads()
        // No engine is ever built: the provider refuses, which is the decode failure.
        let transcriber = DictationTranscriber<Choice>(
            runtime: SpeechRuntimeStore(providers: SpeechRuntimeProviders(
                makeParakeet: { _ in throw SpeechError.missingFile("engine") },
                makeWhisper: { _ in throw SpeechError.missingFile("engine") },
                isWhisperInstalled: { _ in false })),
            storageFolderName: folder,
            logger: Logger(subsystem: "test", category: "transcriber"),
            vocabulary: { reads.add(); return [] },
            record: { _, _ in })

        XCTAssertTrue(transcriber.needsLocalModelBeforeRecording())
        do {
            _ = try await transcriber.transcribe(samples: [0])
            XCTFail("no model is installed")
        } catch {
            XCTAssertTrue(DictationTranscriberError.isModelRequired(error))
        }
        XCTAssertEqual(reads.count, 0)

        let directory = ModelStoreLayout(root: root).modelDirectory(for: Choice.only.spec)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data("{}".utf8).write(to: directory.appendingPathComponent(CoreMLModelValidator.readyMarkerName))
        for attempt in 1...2 {
            do {
                _ = try await transcriber.transcribe(samples: [0])
                XCTFail("the engine cannot be built")
            } catch {
                guard case DictationTranscriberError.localDecodeFailed = error else {
                    return XCTFail("unexpected \(error)")
                }
            }
            XCTAssertEqual(reads.count, attempt)
        }
    }
}
#endif
