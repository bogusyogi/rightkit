#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitAudio
import RightKitSpeech
import RightKitStore
import RightKitVoiceCommand

/// A recording owner that decodes on device while it records and listens for spoken commands.
@MainActor
public protocol DictationSpeechCaptureHost: DictationCaptureHost
where Capture == WarmAudioCapture, Predecoded == DictationTranscription, EngineTag == TranscriptEngineTag {
    associatedtype CommandKind: RawRepresentable & Equatable & Sendable where CommandKind.RawValue == String

    func spokenKind(of command: DetectedKeywordCommand<CommandKind>) -> DictationSpokenCommandKind
    /// Decodes one window off the main actor.
    func staticWindowDecoder(generation: UInt64) -> IncrementalStatic15Decoder.Decode
    func selectedSpeechEngine() -> DictationSpeechEngine
    /// Starts journaling the capture, so a long recording survives the process.
    func startLongFormJournal(sessionID: String, capture: WarmAudioCapture)
}

extension DictationSpeechCaptureHost where CommandKind: DictationSpokenCommandClassifying {
    public func spokenKind(of command: DetectedKeywordCommand<CommandKind>) -> DictationSpokenCommandKind {
        command.kind.spokenKind
    }
}

/// What the shared capture reads from a ``DictationCaptureOwner``. Constraining the host to the
/// class itself would be recursive: the class is generic over the host's own `CommandKind`.
@MainActor
public protocol DictationCaptureOwnerState: AnyObject {
    associatedtype CommandKind: RawRepresentable & Equatable & Sendable where CommandKind.RawValue == String

    var capture: WarmAudioCapture? { get set }
    var sessionID: String? { get }
    var recordingGeneration: UInt64 { get }
    var pendingKeywordCommand: DetectedKeywordCommand<CommandKind>? { get set }
    var recordingMonitor: RecordingMonitor { get }
    var longFormLifecycle: LongFormRecordingLifecycle { get }
    var keywordCommandDetector: KeywordCommandDetector<CommandKind> { get }
    var incrementalStatic15Decoder: IncrementalStatic15Decoder { get }
    var incrementalStatic15Trigger: IncrementalStatic15Trigger { get }
    var realtimeTranscriptCoordinator: RealtimeTranscriptCoordinator { get }
}

extension DictationCaptureOwner: DictationCaptureOwnerState {}

extension DictationSpeechCaptureHost where Self: DictationCaptureOwnerState {
    public var pendingSpokenCommand: DictationSpokenCommandKind? {
        pendingKeywordCommand.map { spokenKind(of: $0) }
    }

    /// The first command of a recording ends it; later ones are ignored.
    public func handleSpokenCommand(_ command: DetectedKeywordCommand<CommandKind>) async {
        guard isRecording, pendingKeywordCommand == nil else { return }
        pendingKeywordCommand = command
        await DictationCapturePipeline.finishForSpokenCommand(self, spokenKind(of: command))
    }

    public func resetDecoder(generation: UInt64) async {
        await incrementalStatic15Decoder.reset(generation: generation)
    }

    public func attachCapture(_ capture: WarmAudioCapture, sessionID newSessionID: String, generation: UInt64) {
        incrementalStatic15Trigger.reset()
        recordingMonitor.automaticSilenceActionPending = false
        keywordCommandDetector.start { [weak self] command in
            Task { @MainActor [weak self] in
                await self?.handleSpokenCommand(command)
            }
        }
        let incrementalTrigger = incrementalStatic15Trigger
        capture.pcmObserver = { [weak self, weak detector = keywordCommandDetector] samples in
            detector?.consume(samples)
            guard incrementalTrigger.shouldRequest(appendedSamples: samples.count) else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, self.sessionID == newSessionID,
                      self.recordingGeneration == generation,
                      let capture = self.capture else { return }
                self.scheduleIncrementalDecode(
                    capture: capture,
                    sessionID: newSessionID,
                    generation: generation
                )
            }
        }
        startLongFormJournal(sessionID: newSessionID, capture: capture)
        realtimeTranscriptCoordinator.start(sessionID: newSessionID)
    }

    private func scheduleIncrementalDecode(
        capture: WarmAudioCapture, sessionID scheduledSessionID: String, generation: UInt64
    ) {
        let scheduler = incrementalStatic15Decoder
        let realtime = realtimeTranscriptCoordinator
        let decode = staticWindowDecoder(generation: generation)
        DictationCapturePipeline.scheduleIncrementalDecode(
            self,
            sessionID: scheduledSessionID,
            generation: generation,
            samples: { capture.samples(from: 0) }
        ) { snapshot in
            let state = await scheduler.consume(samples: snapshot, generation: generation, decode: decode)
            if !state.committedText.isEmpty {
                realtime.publish(partialText: state.committedText, sessionID: scheduledSessionID)
            }
        }
    }

    public func detachCapture(_ capture: WarmAudioCapture) { capture.pcmObserver = nil }

    public func cutSpokenCommand(
        samples: [Float], capture: WarmAudioCapture, sessionID: String
    ) -> (samples: [Float], source: String)? {
        guard let command = pendingKeywordCommand else { return nil }
        let cut = KeywordCommandAudioCut.resolve(
            samples: samples, wakeStartSample: command.wakeStartSample,
            speechStartSample: capture.firstSpeechSample
        )
        trace("kws_audio_cut", [
            "session_id": sessionID,
            "wake_start_sample": command.wakeStartSample,
            "cut_at_sample": cut.cutAt,
            "cut_source": cut.source,
            "original_samples": samples.count,
        ])
        return (Array(samples[..<cut.cutAt]), cut.source)
    }

    public func finishScheduledDecode(
        samples: [Float], generation: UInt64
    ) async throws -> (text: String, value: DictationTranscription) {
        let engine = selectedSpeechEngine()
        let text = try await incrementalStatic15Decoder.finish(
            samples: samples,
            generation: generation,
            decode: staticWindowDecoder(generation: generation)
        )
        return (text, DictationTranscription(text: text, engine: engine))
    }

    public func cancelScheduledDecode(generation: UInt64) async {
        await incrementalStatic15Decoder.cancel(generation: generation)
    }

    public func finishLongForm(samples: [Float], seal: Bool) async {
        await longFormLifecycle.finish(samples: samples, seal: seal)
    }
    public func cancelLongForm() { longFormLifecycle.cancel() }

    public func finishRealtimeTranscript(sessionID: String, finalText: String) {
        realtimeTranscriptCoordinator.finish(sessionID: sessionID, finalText: finalText)
    }

    public func cancelRealtimeTranscript(sessionID: String) {
        realtimeTranscriptCoordinator.cancel(sessionID: sessionID)
    }

    public func stopSpokenCommandDetection() { keywordCommandDetector.stop() }
}
#endif
