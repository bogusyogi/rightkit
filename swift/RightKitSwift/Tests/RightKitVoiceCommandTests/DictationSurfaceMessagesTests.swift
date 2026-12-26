import XCTest
import RightKitStore
@testable import RightKitVoiceCommand

final class DictationSurfaceMessagesTests: XCTestCase {
    private let labels = DictationSurfaceLabels(
        startFailed: { "failed: \($0)" }, noTranscriptToCopy: "none", copied: "copied", ready: "ready",
        noWords: "words", noAudio: "audio", silenceDiscarded: "silence", cancelled: "cancelled",
        discarded: "discarded", commandReady: "command", transcriptionFailed: "transcription")
    private let phases = DictationSurfacePhases(
        noSpeech: "noSpeech", copied: "copied", ready: "ready", failed: "failed", cancelled: "cancelled")

    private func check(
        _ message: DictationSurfaceMessage<String>, _ status: String, _ phase: String,
        _ delay: TimeInterval, _ preview: String? = nil, file: StaticString = #filePath, line: UInt = #line
    ) {
        XCTAssertEqual(message.status, status, file: file, line: line)
        XCTAssertEqual(message.phase, phase, file: file, line: line)
        XCTAssertEqual(message.dismissalDelay, delay, file: file, line: line)
        XCTAssertEqual(message.preview, preview, file: file, line: line)
    }

    func testCaptureEndings() {
        check(labels.message(for: .startFailed(reason: "x"), phases: phases), "failed: x", "failed", 4)
        check(labels.message(for: .spokenCommandCopy(preview: "", copied: false), phases: phases), "none", "noSpeech", 4, "")
        check(labels.message(for: .spokenCommandCopy(preview: "t", copied: true), phases: phases), "copied", "copied", 4, "t")
        check(labels.message(for: .spokenCommandCopy(preview: "t", copied: false), phases: phases), "ready", "ready", 4, "t")
        check(labels.message(for: DictationCaptureEnding.noWords, phases: phases), "words", "noSpeech", 4)
        check(labels.message(for: .noAudio, phases: phases), "audio", "failed", 4)
        check(labels.message(for: .cancelled(initialSilence: true), phases: phases), "silence", "cancelled", 2)
        check(labels.message(for: .cancelled(initialSilence: false), phases: phases), "cancelled", "cancelled", 1.5)
    }

    func testDecodeEndings() {
        check(labels.message(for: DictationSurfaceEnding.noWords, phases: phases), "words", "noSpeech", 4)
        check(labels.message(for: .discarded, phases: phases), "discarded", "cancelled", 1.5)
        check(labels.message(for: .commandReady, phases: phases), "command", "ready", 0)
        check(labels.message(for: .noTranscriptToCopy(preview: ""), phases: phases), "none", "noSpeech", 4, "")
        check(labels.message(for: .copied(preview: "t"), phases: phases), "copied", "copied", 4, "t")
        check(labels.message(for: .ready(preview: "t"), phases: phases), "ready", "ready", 4, "t")
        check(labels.message(for: .failed, phases: phases), "transcription", "failed", 4)
    }

    func testTranscriptionCarriesTheHostEngineName() {
        let decode = DictationTranscription(text: "hi", engine: .parakeetCoreML).decode(engineName: "name")
        XCTAssertEqual(decode.text, "hi")
        XCTAssertEqual(decode.engine, .localModel)
        XCTAssertEqual(decode.engineName, "name")
        XCTAssertEqual(decode.engineTagName, TranscriptEngineTag.localModel.rawValue)
    }
}
