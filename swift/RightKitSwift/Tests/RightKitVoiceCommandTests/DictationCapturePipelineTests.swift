import Foundation
import os
import XCTest
import RightKitAudio
import RightKitStore
@testable import RightKitVoiceCommand

private struct Refused: Error { let refusal: DictationCaptureRefusal }
private struct DecodeFailed: Error {}

private final class FakeCapture {
    var samples = [Float](repeating: 0.25, count: 4_800)
    var running = true
}

@MainActor
private final class FakeCaptureHost: DictationCaptureHost, RecordingSessionHost {
    typealias Capture = FakeCapture
    typealias EngineTag = String
    typealias Predecoded = String

    var sessionID: String?
    var startedAt: Date?
    var recordingURL: URL?
    var capturedSamples: [Float] = []
    var recordingGeneration: UInt64 = 0
    var capture: FakeCapture?
    var startLifecycleTask: Task<Void, Error>?
    var finalizationTask: Task<String, Error>?
    var cancellationInProgress = false
    var incrementalDecodeTask: Task<Void, Never>?
    var isRecording: Bool { capture != nil && sessionID != nil }
    var controlState: RecordingControlState { isRecording ? .recording(sessionID: sessionID ?? "") : .idle }
    let capturePolicy = DictationCapturePolicy(
        foregroundStartSource: "button", noAudioStatus: "no audio",
        logger: Logger(subsystem: "test", category: "pipeline"))
    var pendingSpokenCommand: DictationSpokenCommandKind?
    func clearPendingSpokenCommand() { pendingSpokenCommand = nil }
    func error(for refusal: DictationCaptureRefusal) -> Error { Refused(refusal: refusal) }

    var appActive = true
    var decodeFails = false
    var systemEndsProcessing = false
    var retrySaveFails = false
    var savesBeforeExpiry = false
    var seals: [Bool] = []
    var endings: [DictationCaptureEnding] = []
    var calls: [String] = []
    var snapshot = DictationSnapshot()
    var savedAudio: [Float] = []
    var finished: [DictationTerminalOutcome<String>] = []
    var startedCaptures: [FakeCapture] = []
    let audioFile = FileManager.default.temporaryDirectory.appendingPathComponent("pipeline-\(UUID().uuidString).caf")

    func trace(_ event: String, _ fields: [String: Any]) {}
    func traceLaunch(_ event: String, _ fields: [String: Any]) {}
    func beginTimeline(_ sessionID: String, stage: String) {}
    func mark(_ stage: String, sessionID: String, fields: [String: Any]) {}

    var isSharedStorageAvailable: Bool { true }
    @discardableResult
    func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) -> Bool { mutate(&snapshot); return true }
    func setRecordingActive(_ active: Bool) { calls.append("active:\(active)") }
    func discardPendingShortcut() {}
    func isOwnedByOtherProcess() -> Bool { false }
    func readOwner() -> String? { nil }
    func writeOwner() throws {}
    func clearOwner() { calls.append("clearOwner") }
    var latestTranscript = ""
    var latestTranscriptID: UUID?
    func copyToClipboard(_ text: String, sessionID: String) -> Bool { true }

    func needsLocalModel() -> Bool { false }
    var microphoneAccess: DictationMicrophoneAccess { .granted }
    var isAppActive: Bool { appActive }
    func pauseMedia(sessionID: String, source: String) { calls.append("pauseMedia") }
    func startCapture(source: String, beforeCapture: @escaping @MainActor () async throws -> Void) async throws -> FakeCapture {
        try await beforeCapture()
        let made = FakeCapture()
        startedCaptures.append(made)
        return made
    }
    func stopCapture(_ capture: FakeCapture) { capture.running = false }
    func cancelPendingCaptureStart() {}
    func resetDecoder(generation: UInt64) async {}
    func warmDecoder() {}
    func attachCapture(_ capture: FakeCapture, sessionID: String, generation: UInt64) {}
    func startMeterLoop() {}
    func stopMeterLoop() {}
    func scheduleRecordingLimit() {}
    func cancelLimitTask() {}
    func didStart(sessionID: String) {}
    func startFailureFields(_ error: Error) -> [String: Any] { [:] }
    func startFailureReason(_ error: Error) -> String { "failed" }
    func releaseRecordingAudio() { capture = nil; calls.append("release") }
    func deactivateAudioSession() {}

    func removeOrphanSurfaces() async {}
    func startSurface(sessionID: String) async throws {}
    func surfaceFailure(for error: Error) -> DictationSurfaceFailure {
        DictationSurfaceFailure(canDegrade: false, reason: "unexpected", error: error)
    }
    func announceRecordingStarted() async { calls.append("announce") }
    func showProcessing() async {}
    func endSurface(_ ending: DictationCaptureEnding, sessionID: String) async { endings.append(ending) }

    func beginStopAssertion() -> () -> Void { {} }
    func drainCapture(_ capture: FakeCapture, sessionID: String, source: String) -> (samples: [Float], summary: [String: Any]) {
        capture.running = false
        return (capture.samples, [:])
    }
    func detachCapture(_ capture: FakeCapture) {}
    func cutSpokenCommand(samples: [Float], capture: FakeCapture, sessionID: String) -> (samples: [Float], source: String)? { nil }
    func finishScheduledDecode(samples: [Float], generation: UInt64) async throws -> (text: String, value: String) { ("", "") }
    func cancelScheduledDecode(generation: UInt64) async {}
    func resetDecoderLanguage(generation: UInt64) async {}
    func finishLongForm(samples: [Float], seal: Bool) async { seals.append(seal) }
    func cancelLongForm() {}
    func finishRealtimeTranscript(sessionID: String, finalText: String) {}
    func cancelRealtimeTranscript(sessionID: String) {}
    func stopSpokenCommandDetection() {}
    func saveRetryAudio(samples: [Float], sessionID: String) async -> URL? {
        savedAudio = samples
        if retrySaveFails { return nil }
        FileManager.default.createFile(atPath: audioFile.path, contents: Data([1]))
        return audioFile
    }
    func transcribe(
        samples: [Float], sessionID: String, retryURL: URL?, forcedAction: IOSVoiceCommandAction?,
        onsetCut: Bool, predecoded: String?, ownership: @escaping @MainActor @Sendable () -> Bool
    ) async -> DictationStopOutcome<String> {
        if decodeFails { return .failed(status: "decode failed", sessionID: sessionID, audioURL: retryURL) }
        latestTranscript = "hello"
        return .copied(text: "hello", sessionID: sessionID, engine: "fake", action: nil)
    }
    func performContinued(
        _ work: @escaping @MainActor @Sendable () async -> DictationStopOutcome<String>
    ) async -> DictationContinuedResult<DictationStopOutcome<String>> {
        if savesBeforeExpiry {
            // What the finalizer does on a save: store the transcript, then drop the audio.
            latestTranscript = "hello"
            latestTranscriptID = UUID()
            try? FileManager.default.removeItem(at: audioFile)
            return .aborted
        }
        return systemEndsProcessing ? .aborted : .unavailable
    }
    func didFinish(_ outcome: DictationTerminalOutcome<String>) { finished.append(outcome) }
    func submitStopToOwner(source: String) throws { calls.append("submitStop") }

    // RecordingSessionHost
    var recordingSessionID: String? { sessionID }
    var activeCapture: WarmAudioCapture? { nil }
    func finishRecording(source: String) async {
        calls.append("finish:\(source)")
        do {
            _ = try await DictationCapturePipeline.stop(self, source: source)
        } catch {
            try? await DictationCapturePipeline.cancel(self, source: source)
        }
    }
}

@MainActor
final class DictationCapturePipelineTests: XCTestCase {
    private func recordingHost() async throws -> FakeCaptureHost {
        let host = FakeCaptureHost()
        try await DictationCapturePipeline.start(host, source: "button")
        XCTAssertTrue(host.isRecording)
        return host
    }

    private func assertAudioKept(_ host: FakeCaptureHost, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertFalse(host.isRecording, file: file, line: line)
        XCTAssertEqual(host.savedAudio.count, 4_800, file: file, line: line)
        XCTAssertEqual(host.snapshot.phase, .ready, file: file, line: line)
        XCTAssertEqual(host.startedCaptures.first?.running, false, file: file, line: line)
    }

    func testInterruptionFinishesAndKeepsTheAudio() async throws {
        let host = try await recordingHost()
        await RecordingSessionResponse.interruption(
            host, typeRaw: 1, suppressedUntil: nil, consumeSuppression: {}, trace: { _, _ in })
        XCTAssertTrue(host.calls.contains("finish:interruption"))
        assertAudioKept(host)
    }

    func testOwnActivationInterruptionIsIgnoredOnce() async throws {
        let host = try await recordingHost()
        var consumed = false
        await RecordingSessionResponse.interruption(
            host, typeRaw: 1, suppressedUntil: Date().addingTimeInterval(1),
            consumeSuppression: { consumed = true }, trace: { _, _ in })
        XCTAssertTrue(consumed)
        XCTAssertTrue(host.isRecording)
    }

    func testOnlyALostInputDeviceEndsTheRecording() async throws {
        let host = try await recordingHost()
        await RecordingSessionResponse.routeChange(host, reasonRaw: 1, trace: { _, _ in })
        XCTAssertTrue(host.isRecording)
        await RecordingSessionResponse.routeChange(host, reasonRaw: 2, trace: { _, _ in })
        XCTAssertTrue(host.calls.contains("finish:route_changed"))
        assertAudioKept(host)
    }

    func testMediaServicesResetFinishesARecording() async throws {
        let host = try await recordingHost()
        var stoppedIdle = false
        await RecordingSessionResponse.mediaServicesReset(host, stopIdleCapture: { stoppedIdle = true })
        XCTAssertFalse(stoppedIdle)
        XCTAssertTrue(host.calls.contains("finish:media_services_reset"))
        assertAudioKept(host)
    }

    func testMediaServicesResetWhileIdleReleasesAudio() async {
        let host = FakeCaptureHost()
        var stoppedIdle = false
        await RecordingSessionResponse.mediaServicesReset(host, stopIdleCapture: { stoppedIdle = true })
        XCTAssertTrue(stoppedIdle)
        XCTAssertEqual(host.calls, ["release"])
    }

    func testBackgroundTransitions() async throws {
        let host = FakeCaptureHost()
        host.appActive = false
        try await DictationCapturePipeline.start(host, source: "intent")
        XCTAssertTrue(host.calls.contains("pauseMedia"))
        XCTAssertTrue(host.calls.contains("announce"))
        // Losing the foreground is not a reason to stop.
        await RecordingSessionResponse.sessionBecameInactive(host, wasSystemDeactivation: false)
        XCTAssertTrue(host.isRecording)
        await RecordingSessionResponse.sessionBecameInactive(host, wasSystemDeactivation: true)
        XCTAssertTrue(host.calls.contains("finish:audio_session_inactive"))
        assertAudioKept(host)
    }

    func testFailedDecodeKeepsTheSavedAudio() async throws {
        let host = try await recordingHost()
        host.decodeFails = true
        do {
            _ = try await DictationCapturePipeline.stop(host, source: "button")
            XCTFail("a failed decode must throw")
        } catch let error as Refused {
            XCTAssertEqual(error.refusal, .transcriptionFailed(status: "decode failed"))
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: host.audioFile.path))
        XCTAssertEqual(host.snapshot.phase, .failed)
    }

    func testSystemEndingTranscriptionKeepsTheAudioForARetry() async throws {
        let host = try await recordingHost()
        host.systemEndsProcessing = true
        do {
            _ = try await DictationCapturePipeline.stop(host, source: "button")
            XCTFail("an interrupted transcription must throw")
        } catch is Refused {}
        XCTAssertTrue(FileManager.default.fileExists(atPath: host.audioFile.path))
        XCTAssertEqual(host.snapshot.phase, .failed)
        XCTAssertEqual(host.endings, [.interrupted])
        guard case .failed(let failure) = host.finished.last else { return XCTFail("no retryable failure") }
        XCTAssertEqual(failure.audioURL, host.audioFile)
    }

    func testExpiryAfterTheSaveEndsAsSaved() async throws {
        let host = try await recordingHost()
        host.savesBeforeExpiry = true
        let text = try await DictationCapturePipeline.stop(host, source: "button")
        XCTAssertEqual(text, "hello")
        XCTAssertEqual(host.snapshot.phase, .ready)
        XCTAssertEqual(host.snapshot.resultID, host.latestTranscriptID)
        XCTAssertEqual(host.endings, [.spokenCommandCopy(preview: "hello", copied: true)])
    }

    func testJournalStaysOpenWhenItIsTheOnlyCopy() async throws {
        let host = try await recordingHost()
        host.retrySaveFails = true
        host.systemEndsProcessing = true
        do {
            _ = try await DictationCapturePipeline.stop(host, source: "button")
            XCTFail("an interrupted transcription must throw")
        } catch is Refused {}
        XCTAssertEqual(host.seals, [false])
    }

    func testCancelDiscardsAndRefusesASecondCancel() async throws {
        let host = try await recordingHost()
        try await DictationCapturePipeline.cancel(host, source: "button")
        XCTAssertEqual(host.snapshot.phase, .cancelled)
        XCTAssertEqual(host.startedCaptures.first?.running, false)
        do {
            try await DictationCapturePipeline.cancel(host, source: "button")
            XCTFail("nothing is left to cancel")
        } catch let error as Refused {
            XCTAssertEqual(error.refusal, .notRecording)
        }
    }

    func testSystemFinishKeepsTheAudio() async throws {
        let host = try await recordingHost()
        await DictationCapturePipeline.finishFromSystem(host, source: "interruption")
        assertAudioKept(host)
    }

    func testSystemFinishLeavesAStopInFlightAlone() async throws {
        let host = try await recordingHost()
        host.finalizationTask = Task { "" }
        await DictationCapturePipeline.finishFromSystem(host, source: "route_changed")
        XCTAssertTrue(host.isRecording)
        XCTAssertEqual(host.startedCaptures.first?.running, true)
        host.finalizationTask = nil
    }
}
