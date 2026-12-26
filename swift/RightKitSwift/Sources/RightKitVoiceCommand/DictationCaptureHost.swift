import Foundation
import os
import RightKitStore

/// Why a capture action was refused. The host turns each into its own user-facing error.
public enum DictationCaptureRefusal: Equatable, Sendable {
    case busy
    case storageUnavailable
    case anotherOwnerActive(ownerProcessID: String)
    case alreadyRecording
    case modelRequired
    case permissionUndetermined
    case permissionDenied
    case notRecording
    case transcriptionFailed(status: String)
}

public enum DictationMicrophoneAccess: Equatable, Sendable {
    case undetermined
    case denied
    case granted
}

/// A stop, send or cancel spoken while recording.
public enum DictationSpokenCommandKind: Equatable, Sendable, CaseIterable {
    case stop
    case send
    case cancel

    public var action: IOSVoiceCommandAction? {
        switch self {
        case .stop: return .copyTranscript
        case .send: return .copyTranscriptAndPromptSend
        case .cancel: return nil
        }
    }
}

/// What the system surface (live activity) should show when capture ends without a finalized decode.
public enum DictationCaptureEnding: Equatable, Sendable {
    case startFailed(reason: String)
    case spokenCommandCopy(preview: String, copied: Bool)
    case noWords
    case noAudio
    case cancelled(initialSilence: Bool)
    /// The system ended transcription; the audio is kept for a retry.
    case interrupted
}

/// Why the system surface could not be shown.
public struct DictationSurfaceFailure {
    /// True when a foreground start may carry on without the surface.
    public var canDegrade: Bool
    public var reason: String
    /// Thrown when the start cannot carry on.
    public var error: Error

    public init(canDegrade: Bool, reason: String, error: Error) {
        self.canDegrade = canDegrade
        self.reason = reason
        self.error = error
    }
}

/// What background-capable processing did with the decode.
public enum DictationContinuedResult<Outcome: Sendable>: Sendable {
    case completed(Outcome)
    case unavailable
    case aborted
}

public struct DictationCapturePolicy: Sendable {
    /// Fewer samples than this cannot be decoded (100 ms at 16 kHz).
    public var minimumSamples: Int
    /// The one source that may record without a system surface while the app is active.
    public var foregroundStartSource: String
    /// Status stored when a stop finds no audio at all.
    public var noAudioStatus: String
    public var logger: Logger

    public init(minimumSamples: Int = 1600, foregroundStartSource: String,
                noAudioStatus: String, logger: Logger) {
        self.minimumSamples = minimumSamples
        self.foregroundStartSource = foregroundStartSource
        self.noAudioStatus = noAudioStatus
        self.logger = logger
    }
}

/// The recording owner's state and effects, as driven by ``DictationCapturePipeline``.
@MainActor
public protocol DictationCaptureHost: AnyObject, Sendable {
    associatedtype Capture: AnyObject
    associatedtype EngineTag: Equatable & Sendable
    /// A transcript decoded before the final pass, in the host's decoder type.
    associatedtype Predecoded: Sendable

    // State
    var sessionID: String? { get set }
    var startedAt: Date? { get set }
    var recordingURL: URL? { get set }
    var capturedSamples: [Float] { get set }
    var recordingGeneration: UInt64 { get set }
    var capture: Capture? { get set }
    var startLifecycleTask: Task<Void, Error>? { get set }
    var finalizationTask: Task<String, Error>? { get set }
    var cancellationInProgress: Bool { get set }
    var incrementalDecodeTask: Task<Void, Never>? { get set }
    var isRecording: Bool { get }
    var controlState: RecordingControlState { get }
    var capturePolicy: DictationCapturePolicy { get }
    var pendingSpokenCommand: DictationSpokenCommandKind? { get }
    func clearPendingSpokenCommand()
    func error(for refusal: DictationCaptureRefusal) -> Error

    // Telemetry
    func trace(_ event: String, _ fields: [String: Any])
    func traceLaunch(_ event: String, _ fields: [String: Any])
    func beginTimeline(_ sessionID: String, stage: String)
    func mark(_ stage: String, sessionID: String, fields: [String: Any])

    // Shared storage and ownership
    var isSharedStorageAvailable: Bool { get }
    @discardableResult
    func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) -> Bool
    func setRecordingActive(_ active: Bool)
    func discardPendingShortcut()
    func isOwnedByOtherProcess() -> Bool
    func readOwner() -> String?
    func writeOwner() throws
    func clearOwner()
    var latestTranscript: String { get }
    var latestTranscriptID: UUID? { get }
    func copyToClipboard(_ text: String, sessionID: String) -> Bool

    // Start
    func needsLocalModel() -> Bool
    var microphoneAccess: DictationMicrophoneAccess { get }
    var isAppActive: Bool { get }
    func pauseMedia(sessionID: String, source: String)
    func startCapture(source: String, beforeCapture: @escaping @MainActor () async throws -> Void) async throws -> Capture
    func stopCapture(_ capture: Capture)
    func cancelPendingCaptureStart()
    func resetDecoder(generation: UInt64) async
    func warmDecoder()
    func attachCapture(_ capture: Capture, sessionID: String, generation: UInt64)
    func startMeterLoop()
    func stopMeterLoop()
    func scheduleRecordingLimit()
    func cancelLimitTask()
    func didStart(sessionID: String)
    func startFailureFields(_ error: Error) -> [String: Any]
    func startFailureReason(_ error: Error) -> String
    func releaseRecordingAudio()
    func deactivateAudioSession()

    // System surface
    func removeOrphanSurfaces() async
    func startSurface(sessionID: String) async throws
    func surfaceFailure(for error: Error) -> DictationSurfaceFailure
    func announceRecordingStarted() async
    func showProcessing() async
    func endSurface(_ ending: DictationCaptureEnding, sessionID: String) async

    // Stop
    /// Returns a closure that releases the background-execution assertion.
    func beginStopAssertion() -> () -> Void
    /// Stops the capture and returns every sample it holds.
    func drainCapture(_ capture: Capture, sessionID: String, source: String) -> (samples: [Float], summary: [String: Any])
    func detachCapture(_ capture: Capture)
    func cutSpokenCommand(samples: [Float], capture: Capture, sessionID: String) -> (samples: [Float], source: String)?
    func finishScheduledDecode(samples: [Float], generation: UInt64) async throws -> (text: String, value: Predecoded)
    func cancelScheduledDecode(generation: UInt64) async
    func resetDecoderLanguage(generation: UInt64) async
    /// `seal` is false when the journal holds the only copy of the audio; a later call seals it.
    func finishLongForm(samples: [Float], seal: Bool) async
    func cancelLongForm()
    func finishRealtimeTranscript(sessionID: String, finalText: String)
    func cancelRealtimeTranscript(sessionID: String)
    func stopSpokenCommandDetection()
    func saveRetryAudio(samples: [Float], sessionID: String) async -> URL?
    func transcribe(
        samples: [Float], sessionID: String, retryURL: URL?, forcedAction: IOSVoiceCommandAction?,
        onsetCut: Bool, predecoded: Predecoded?, ownership: @escaping @MainActor @Sendable () -> Bool
    ) async -> DictationStopOutcome<EngineTag>
    func performContinued(
        _ work: @escaping @MainActor @Sendable () async -> DictationStopOutcome<EngineTag>
    ) async -> DictationContinuedResult<DictationStopOutcome<EngineTag>>
    func didFinish(_ outcome: DictationTerminalOutcome<EngineTag>)
    /// Asks the process that owns the recording to stop it.
    func submitStopToOwner(source: String) throws
}
