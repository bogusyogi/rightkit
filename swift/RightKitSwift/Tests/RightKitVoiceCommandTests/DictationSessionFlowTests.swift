import Foundation
import XCTest
@testable import RightKitVoiceCommand

@MainActor
private final class FakeSessionHost: DictationSessionHost {
    var isRecording = false
    var isTranscribing = false
    var isMicTesting = false
    var status = ""
    var latestAudioURL: URL?
    var recordingStartedAt: CFAbsoluteTime?
    var currentSessionID: String?
    var modelRequiredForDictation = false
    var latestSavedTranscript = "saved"
    var latestSavedTranscriptID: UUID? = UUID()
    var startError: DictationStartFailure?
    var stopError: DictationStopFailure?
    var permissionGranted = true
    var recovered: URL?
    var retryOutcome: DictationStopOutcome<Int> = .cancelled(sessionID: "r")
    var inserted = 0
    var calls: [String] = []
    private struct Failure: Error {}

    func startCapture() async throws {
        calls.append("start")
        if startError != nil { throw Failure() }
    }
    func stopCapture(source: String) async throws {
        calls.append("stop:\(source)")
        if stopError != nil { throw Failure() }
    }
    func cancelCapture() async throws { calls.append("cancel") }
    func startFailure(for error: Error) -> DictationStartFailure { startError ?? .other }
    func stopFailure(for error: Error) -> DictationStopFailure { stopError ?? .other }
    func startFailureReason(for error: Error) -> String { "boom" }
    func requestMicrophonePermission() async -> Bool { permissionGranted }
    func startMeterPolling() {}
    func stopMeterPolling() {}
    func showWarning(_ message: String, seconds: Double) {}
    func recordStartedFeedback() {}
    func recordStoppedFeedback() {}
    func recordCancelledFeedback() {}
    func markStopTapped() {}
    func containsTranscript(id: UUID) -> Bool { false }
    func insertTranscript(id: UUID, text: String, engine: Int) { inserted += 1 }
    func reloadTranscripts() async {}
    func transcriptBecameVisible(sessionID: String) {}
    func transcriptHandled(sessionID: String, characters: Int) {}
    func openTarget(_ target: IOSOpenTarget) { calls.append("open") }
    func runShortcut(named name: String) { calls.append("shortcut:\(name)") }
    func copyLatestTranscript() { calls.append("copy") }
    func sessionDidEnd() async { calls.append("end") }
    func recoverJournaledAudio() async -> URL? { recovered }
    func showRetryProcessing() async {}
    func transcribeRetry(_ url: URL, sessionID: String) async -> DictationStopOutcome<Int> { retryOutcome }
}

private let sessionCopy = DictationSessionCopy(
    recording: "recording", storageUnavailable: "storage", modelRequiredStatus: "model",
    modelRequiredNotice: "model-notice", permissionRequired: "permission", permissionDenied: "denied",
    startFailed: { "start:\($0)" }, transcribing: "transcribing", noActiveRecordingToStop: "no-stop",
    noTranscriptCaptured: "no-transcript", stopFailed: "stop-failed", transcriptReady: "ready",
    promptSendSuffix: " send", opening: { _ in "opening" }, runningShortcut: { $0 },
    recordingCancelled: "cancelled", transcriptionFailedStatus: { "failed:\($0)" },
    transcriptionFailedNotice: { $0 }, emptyRetryable: "retryable", recovered: "recovered",
    nothingToRetry: "nothing", retrying: "retrying", noActiveRecordingToCancel: "no-cancel")

@MainActor
final class DictationSessionFlowTests: XCTestCase {
    private func makeFile() -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        FileManager.default.createFile(atPath: url.path, contents: Data([1]))
        return url
    }

    func testStartFailuresReturnToIdle() async {
        let cases: [(DictationStartFailure, String)] = [
            (.storageUnavailable, "storage"), (.modelRequired, "model"), (.other, "start:boom"),
            (.permissionUndetermined, "start:boom"),
        ]
        for (failure, status) in cases {
            let host = FakeSessionHost()
            host.startError = failure
            await DictationSessionFlow.start(host, copy: sessionCopy)
            XCTAssertFalse(host.isRecording)
            XCTAssertEqual(host.status, status)
        }
        let denied = FakeSessionHost()
        denied.startError = .permissionUndetermined
        denied.permissionGranted = false
        await DictationSessionFlow.start(denied, copy: sessionCopy)
        XCTAssertEqual(denied.status, "permission")
        XCTAssertEqual(denied.calls, ["start"])
    }

    func testStopAndStopFailures() async {
        let cases: [(DictationStopFailure?, String, Bool)] = [
            (nil, "transcribing", true), (.notRecording, "no-stop", false),
            (.empty, "no-transcript", false), (.other, "stop-failed", false),
        ]
        for (failure, status, transcribing) in cases {
            let host = FakeSessionHost()
            host.isRecording = true
            host.stopError = failure
            await DictationSessionFlow.toggle(host, copy: sessionCopy)
            XCTAssertEqual(host.calls, ["stop:manual"])
            XCTAssertEqual(host.status, status)
            XCTAssertEqual(host.isTranscribing, transcribing)
        }
    }

    func testCaptureStartedAndCancel() async {
        let host = FakeSessionHost()
        DictationSessionFlow.captureStarted(host, sessionID: "s", copy: sessionCopy)
        XCTAssertTrue(host.isRecording)
        XCTAssertEqual(host.currentSessionID, "s")
        await DictationSessionFlow.cancel(host, copy: sessionCopy)
        XCTAssertEqual(host.calls, ["cancel"])
    }

    func testEveryOutcomeSettlesTheSession() async {
        let file = makeFile()
        defer { try? FileManager.default.removeItem(at: file) }
        let cases: [(DictationTerminalOutcome<Int>, String, URL?)] = [
            (.transcript(text: "t", sessionID: "s", engine: 1, action: .copyTranscriptAndPromptSend), "ready send", nil),
            (.commandOnly(.openApp(.mail), sessionID: "s"), "opening", nil),
            (.empty(sessionID: "s", audioURL: file), "retryable", file),
            (.empty(sessionID: "s", audioURL: nil), "no-transcript", nil),
            (.failed(DictationFailure(status: "x", sessionID: "s", audioURL: file)), "failed:x", file),
            (.cancelled(sessionID: "s"), "cancelled", nil),
        ]
        for (outcome, status, audio) in cases {
            let host = FakeSessionHost()
            host.isRecording = true
            host.isTranscribing = true
            await DictationSessionFlow.finished(host, outcome: outcome, copy: sessionCopy)
            XCTAssertFalse(host.isRecording)
            XCTAssertFalse(host.isTranscribing)
            XCTAssertEqual(host.status, status)
            XCTAssertEqual(host.latestAudioURL, audio)
            XCTAssertEqual(host.calls.last, "end")
        }
    }

    func testRecoveryAndRetry() async {
        let file = makeFile()
        defer { try? FileManager.default.removeItem(at: file) }
        let host = FakeSessionHost()
        host.recovered = file
        await DictationSessionFlow.recoverInterrupted(host, copy: sessionCopy)
        XCTAssertEqual(host.latestAudioURL, file)
        host.retryOutcome = .failed(status: "x", sessionID: "r", audioURL: file)
        await DictationSessionFlow.retry(host, copy: sessionCopy)
        XCTAssertEqual(host.latestAudioURL, file)
        XCTAssertEqual(host.status, "failed:x")

        let empty = FakeSessionHost()
        await DictationSessionFlow.retry(empty, copy: sessionCopy)
        XCTAssertEqual(empty.status, "nothing")
    }
}
