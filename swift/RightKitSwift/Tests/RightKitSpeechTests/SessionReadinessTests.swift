#if !os(watchOS)
import Foundation
import XCTest
@testable import RightKitSpeech

private struct FixtureModel: SpeechRuntimeModelRepresenting {
    var runtimeModelID: String { "fixture" }
    var engineKind: SpeechEngineKind { .whisper }
}

final class SessionReadinessTests: XCTestCase {
    func testAMissingModelBlocksRecordingUntilTheReadyMarkerExists() throws {
        let scratch = FileManager.default.temporaryDirectory
            .appendingPathComponent("rightkit-session-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: scratch) }
        // No engine is ever built: readiness only reads the model directory.
        let session = OnDeviceSpeechSession<FixtureModel>(
            runtime: SpeechRuntimeStore(providers: SpeechRuntimeProviders(
                makeParakeet: { _ in throw SpeechError.missingFile("unused") },
                makeWhisper: { _ in throw SpeechError.missingFile("unused") },
                isWhisperInstalled: { _ in false }
            )),
            selectedModel: { FixtureModel() },
            modelDirectory: { _ in scratch },
            modelRequired: { SpeechError.missingFile("model") },
            decodeFailed: { $0 }
        )

        XCTAssertTrue(session.needsModel, "missing model should block recording")

        try Data("{}".utf8).write(to: scratch.appendingPathComponent(CoreMLModelValidator.readyMarkerName))
        XCTAssertFalse(session.needsModel, "ready model should allow recording")
        XCTAssertEqual(
            SpeechRuntimeStore.cacheKey(for: URL(fileURLWithPath: "/tmp/../tmp/model")),
            "/tmp/model",
            "runtime cache key should be standardized"
        )
    }
}
#endif
