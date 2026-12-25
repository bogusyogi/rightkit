#if os(iOS)
import Foundation
import RightKitAudio
import RightKitSpeech
import RightKitVoiceCommand

/// A ``DictationCaptureOwner`` that records through ``RecordingSessionEngine``.
@MainActor
open class DictationEngineCaptureOwner<CommandKind>: DictationCaptureOwner<CommandKind>
where CommandKind: RawRepresentable & Equatable & Sendable, CommandKind.RawValue == String {
    public let sessionEngine: RecordingSessionEngine

    /// The host sets `sessionEngine.host` and installs its observers once it is initialized.
    public init(
        sessionEngine: RecordingSessionEngine,
        recordingMonitor: RecordingMonitor,
        longFormLifecycle: LongFormRecordingLifecycle,
        keywordCommandDetector: KeywordCommandDetector<CommandKind>
    ) {
        self.sessionEngine = sessionEngine
        super.init(
            recordingMonitor: recordingMonitor,
            longFormLifecycle: longFormLifecycle,
            keywordCommandDetector: keywordCommandDetector
        )
    }

    deinit {
        sessionEngine.cancelPendingStart()
    }

    public func startCapture(
        source: String,
        beforeCapture: @escaping @MainActor () async throws -> Void
    ) async throws -> WarmAudioCapture {
        try await sessionEngine.startCapture(source: source, beforeCapture: beforeCapture)
    }

    public func stopCapture(_ capture: WarmAudioCapture) { capture.stop() }
    public func cancelPendingCaptureStart() { sessionEngine.captureLifecycleTask?.cancel() }
    public func deactivateAudioSession() { sessionEngine.deactivate(source: "stop_or_cancel") }

    public func startLongFormJournal(sessionID: String, capture: WarmAudioCapture) {
        longFormLifecycle.start(sessionID: sessionID, capture: capture)
    }

    public func drainCapture(
        _ capture: WarmAudioCapture, sessionID: String, source: String
    ) -> (samples: [Float], summary: [String: Any]) {
        capture.drain(sessionID: sessionID, source: source, attemptIndex: sessionEngine.lastStartAttemptIndex)
    }
}

/// A ``DictationCaptureOwnerState`` that records through ``RecordingSessionEngine``.
@MainActor
public protocol DictationEngineCaptureOwnerState: DictationCaptureOwnerState {
    var sessionEngine: RecordingSessionEngine { get }
    func deactivateAudioSession()
}

extension DictationEngineCaptureOwner: DictationEngineCaptureOwnerState {}

extension DictationSpeechCaptureHost where Self: DictationEngineCaptureOwnerState {
    public func releaseRecordingAudio() {
        sessionEngine.warmCapture.stop()
        capture = nil
        deactivateAudioSession()
        trace("record_audio_released", ["engine_running": sessionEngine.warmCapture.isMonitoring])
    }
}
#endif
