#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitAudio
import RightKitSpeech
import RightKitStore
import RightKitVoiceCommand

/// The state of the one recording owner. The host subclasses it, so there is still one object, on the
/// main actor, holding the session; ``DictationCapturePipeline`` drives it.
@MainActor
open class DictationCaptureOwner<CommandKind>
where CommandKind: RawRepresentable & Equatable & Sendable, CommandKind.RawValue == String {
    public var capture: WarmAudioCapture?
    public var sessionID: String?
    public var startedAt: Date?
    public var recordingURL: URL?
    public var capturedSamples: [Float] = []
    public var recordingGeneration: UInt64 = 0
    public var startLifecycleTask: Task<Void, Error>?
    public var finalizationTask: Task<String, Error>?
    public var cancellationInProgress = false
    public var incrementalDecodeTask: Task<Void, Never>?
    public var pendingKeywordCommand: DetectedKeywordCommand<CommandKind>?
    public var startCompletion: ((String) -> Void)?
    public var stopCompletion: ((DictationTerminalOutcome<TranscriptEngineTag>) -> Void)?

    public let recordingMonitor: RecordingMonitor
    public let longFormLifecycle: LongFormRecordingLifecycle
    public let keywordCommandDetector: KeywordCommandDetector<CommandKind>
    public let incrementalStatic15Decoder = IncrementalStatic15Decoder()
    public let incrementalStatic15Trigger = IncrementalStatic15Trigger()
    public let realtimeTranscriptCoordinator = RealtimeTranscriptCoordinator()

    /// The host sets `recordingMonitor.host` once it is initialized.
    public init(
        recordingMonitor: RecordingMonitor,
        longFormLifecycle: LongFormRecordingLifecycle,
        keywordCommandDetector: KeywordCommandDetector<CommandKind>
    ) {
        self.recordingMonitor = recordingMonitor
        self.longFormLifecycle = longFormLifecycle
        self.keywordCommandDetector = keywordCommandDetector
    }

    deinit {
        startLifecycleTask?.cancel()
        finalizationTask?.cancel()
        incrementalDecodeTask?.cancel()
    }

    public func startMeterLoop() { recordingMonitor.startMeterLoop() }
    public func stopMeterLoop() { recordingMonitor.stopMeterLoop() }
    public func scheduleRecordingLimit() { recordingMonitor.scheduleRecordingLimit() }
    public func cancelLimitTask() { recordingMonitor.cancelLimitTask() }

    public func clearPendingSpokenCommand() { pendingKeywordCommand = nil }
    public func didStart(sessionID: String) { startCompletion?(sessionID) }
    public func didFinish(_ outcome: DictationTerminalOutcome<TranscriptEngineTag>) { stopCompletion?(outcome) }
}
#endif
