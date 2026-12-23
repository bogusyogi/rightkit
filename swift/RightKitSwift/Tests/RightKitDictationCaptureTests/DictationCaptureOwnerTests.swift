#if !os(watchOS)
import Foundation
import os
import XCTest
import RightKitAudio
import RightKitSpeech
import RightKitStore
import RightKitVoiceCommand
@testable import RightKitDictationCapture

private enum Command: String, Sendable { case stop, send, cancel }
private struct Refused: Error { let refusal: DictationCaptureRefusal }
private struct DecodeFailed: Error {}

private final class FakeSpotter: KeywordSpotting {
    func reset() {}
    func consume(_ samples: [Float]) -> KeywordCascadeHit? {
        KeywordCascadeHit(command: "stop", wakeStartSample: 0)
    }
}

@MainActor
private final class Owner: DictationCaptureOwner<Command>, DictationSpeechCaptureHost {
    typealias CommandKind = Command

    let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    var audioFile: URL { root.appendingPathComponent("retry.wav") }
    var events: [String] = []
    var saves: [[Float]] = []
    var transcribed: [Float] = []
    var forced: IOSVoiceCommandAction?
    var decodeThrows = false
    var holdTranscription = false
    var heldTranscription: CheckedContinuation<Void, Never>?

    init() {
        super.init(
            recordingMonitor: RecordingMonitor(
                policy: RecordingMonitorPolicy(maxDuration: 600),
                logger: Logger(subsystem: "test", category: "owner"),
                record: { _, _ in }),
            longFormLifecycle: LongFormRecordingLifecycle(store: RecordingCheckpointStore(
                root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString))),
            keywordCommandDetector: KeywordCommandDetector<Command>(
                queueLabel: "test.kws", runtimeName: "test",
                makeSpotter: { FakeSpotter() }, record: { _, _ in }))
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    var isRecording: Bool { capture != nil && sessionID != nil }
    var controlState: RecordingControlState { isRecording ? .recording(sessionID: sessionID ?? "") : .idle }
    let capturePolicy = DictationCapturePolicy(
        foregroundStartSource: "button", noAudioStatus: "no audio",
        logger: Logger(subsystem: "test", category: "owner"))
    func error(for refusal: DictationCaptureRefusal) -> Error { Refused(refusal: refusal) }
    func spokenKind(of command: DetectedKeywordCommand<Command>) -> DictationSpokenCommandKind {
        MainActor.preconditionIsolated()
        switch command.kind {
        case .stop: return .stop
        case .send: return .send
        case .cancel: return .cancel
        }
    }
    func staticWindowDecoder(generation: UInt64) -> IncrementalStatic15Decoder.Decode {
        let fails = decodeThrows
        return { _ in
            if fails { throw DecodeFailed() }
            return "window"
        }
    }
    func selectedSpeechEngine() -> DictationSpeechEngine { .whisperCoreML }
    func startLongFormJournal(sessionID: String, capture: WarmAudioCapture) { events.append("journal") }

    func trace(_ event: String, _ fields: [String: Any]) {}
    func traceLaunch(_ event: String, _ fields: [String: Any]) {}
    func beginTimeline(_ sessionID: String, stage: String) {}
    func mark(_ stage: String, sessionID: String, fields: [String: Any]) {}
    var isSharedStorageAvailable: Bool { true }
    func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) -> Bool {
        var snapshot = DictationSnapshot()
        mutate(&snapshot)
        return true
    }
    func setRecordingActive(_ active: Bool) {}
    func discardPendingShortcut() {}
    func isOwnedByOtherProcess() -> Bool { false }
    func readOwner() -> String? { nil }
    func writeOwner() throws {}
    func clearOwner() {}
    var latestTranscript = ""
    var latestTranscriptID: UUID? { nil }
    func copyToClipboard(_ text: String, sessionID: String) -> Bool { true }
    func needsLocalModel() -> Bool { false }
    var microphoneAccess: DictationMicrophoneAccess { .granted }
    var isAppActive: Bool { true }
    func pauseMedia(sessionID: String, source: String) {}
    func startCapture(source: String, beforeCapture: @escaping @MainActor () async throws -> Void) async throws -> WarmAudioCapture {
        try await beforeCapture()
        events.append("capture")
        return WarmAudioCapture()
    }
    func stopCapture(_ capture: WarmAudioCapture) {}
    func cancelPendingCaptureStart() {}
    func warmDecoder() {}
    func startFailureFields(_ error: Error) -> [String: Any] { [:] }
    func startFailureReason(_ error: Error) -> String { "failed" }
    func releaseRecordingAudio() { capture = nil; events.append("release") }
    func deactivateAudioSession() {}
    func removeOrphanSurfaces() async {}
    func startSurface(sessionID: String) async throws { events.append("surface") }
    func surfaceFailure(for error: Error) -> DictationSurfaceFailure {
        DictationSurfaceFailure(canDegrade: false, reason: "unexpected", error: error)
    }
    func announceRecordingStarted() async {}
    func showProcessing() async {}
    func endSurface(_ ending: DictationCaptureEnding, sessionID: String) async {}
    func beginStopAssertion() -> () -> Void { {} }
    func drainCapture(_ capture: WarmAudioCapture, sessionID: String, source: String) -> (samples: [Float], summary: [String: Any]) {
        events.append("drain")
        return ([Float](repeating: 0.25, count: 4_800), [:])
    }
    func resetDecoderLanguage(generation: UInt64) async {}
    func saveRetryAudio(samples: [Float], sessionID: String) async -> URL? {
        events.append("save")
        saves.append(samples)
        FileManager.default.createFile(atPath: audioFile.path, contents: Data([1]))
        return audioFile
    }
    func transcribe(
        samples: [Float], sessionID: String, retryURL: URL?, forcedAction: IOSVoiceCommandAction?,
        onsetCut: Bool, predecoded: DictationTranscription?,
        ownership: @escaping @MainActor @Sendable () -> Bool
    ) async -> DictationStopOutcome<TranscriptEngineTag> {
        events.append("transcribe")
        transcribed = samples
        forced = forcedAction
        if holdTranscription {
            await withCheckedContinuation { heldTranscription = $0 }
        }
        return .copied(text: "hello", sessionID: sessionID, engine: .localModel, action: forcedAction)
    }
    func performContinued(
        _ work: @escaping @MainActor @Sendable () async -> DictationStopOutcome<TranscriptEngineTag>
    ) async -> DictationContinuedResult<DictationStopOutcome<TranscriptEngineTag>> { .unavailable }
    func submitStopToOwner(source: String) throws {}
}

@MainActor
final class DictationCaptureOwnerTests: XCTestCase {
    private func recording() async throws -> Owner {
        let owner = Owner()
        try await DictationCapturePipeline.start(owner, source: "button")
        XCTAssertTrue(owner.isRecording)
        return owner
    }

    func testStartAndStopRunInOrder() async throws {
        let owner = try await recording()
        let capture = try XCTUnwrap(owner.capture)
        XCTAssertNotNil(capture.pcmObserver)
        XCTAssertEqual(owner.realtimeTranscriptCoordinator.current?.sessionID, owner.sessionID)
        _ = try await DictationCapturePipeline.stop(owner, source: "button")
        XCTAssertNil(capture.pcmObserver)
        XCTAssertEqual(
            owner.events.filter { $0 != "release" },
            ["surface", "capture", "journal", "drain", "save", "transcribe"])
        XCTAssertLessThan(
            try XCTUnwrap(owner.events.firstIndex(of: "release")),
            try XCTUnwrap(owner.events.firstIndex(of: "save")))
    }

    func testSpokenCommandFromTheDetectorQueueStopsOnTheMainActor() async throws {
        let owner = try await recording()
        let finished = expectation(description: "stopped")
        owner.stopCompletion = { _ in finished.fulfill() }
        let observer = try XCTUnwrap(owner.capture?.pcmObserver)
        DispatchQueue.global().async { observer([0.1, 0.2]) }
        await fulfillment(of: [finished], timeout: 5)
        XCTAssertEqual(owner.forced, .copyTranscript)
        XCTAssertEqual(owner.transcribed.count, 4_800)
    }

    func testOneOwnerAtATime() async throws {
        let owner = try await recording()
        let session = owner.sessionID
        let capture = owner.capture
        do {
            try await DictationCapturePipeline.start(owner, source: "button")
            XCTFail("a second recording must be refused")
        } catch let error as Refused {
            XCTAssertEqual(error.refusal, .alreadyRecording)
        }
        XCTAssertEqual(owner.sessionID, session)
        XCTAssertTrue(owner.capture === capture)
        owner.pendingKeywordCommand = DetectedKeywordCommand(kind: .stop, wakeStartSample: 0)
        await owner.handleSpokenCommand(DetectedKeywordCommand(kind: .cancel, wakeStartSample: 0))
        XCTAssertEqual(owner.pendingKeywordCommand?.kind, .stop)
        XCTAssertTrue(owner.isRecording)
        try await DictationCapturePipeline.cancel(owner, source: "button")
    }

    func testASaveInProgressSurvivesASecondAudioEvent() async throws {
        let owner = try await recording()
        owner.holdTranscription = true
        let stop = Task { @MainActor in try await DictationCapturePipeline.stop(owner, source: "button") }
        while owner.heldTranscription == nil { await Task.yield() }
        await DictationCapturePipeline.finishFromSystem(owner, source: "interruption")
        await owner.handleSpokenCommand(DetectedKeywordCommand(kind: .cancel, wakeStartSample: 0))
        owner.heldTranscription?.resume()
        _ = try await stop.value
        XCTAssertEqual(owner.saves.map(\.count), [4_800])
        XCTAssertTrue(FileManager.default.fileExists(atPath: owner.audioFile.path))
    }

    func testADecodeErrorKeepsTheCapturedAudio() async throws {
        let owner = try await recording()
        owner.decodeThrows = true
        _ = try await DictationCapturePipeline.stop(owner, source: "button")
        XCTAssertEqual(owner.saves.map(\.count), [4_800])
        XCTAssertEqual(owner.transcribed.count, 4_800)
    }
}
#endif
