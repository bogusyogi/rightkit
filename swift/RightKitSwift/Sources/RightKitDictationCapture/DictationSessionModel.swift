#if os(iOS)
import Combine
import Foundation
import RightKitAudio
import RightKitStore
import RightKitVoiceCommand

/// The state a dictation screen observes, with the parts of ``DictationSessionHost`` that need
/// only RightKit types. The host subclasses it, conforms the subclass to
/// ``DictationSessionHost`` and `MicrophoneMeteringHost`, and supplies wording, feedback,
/// telemetry and the system effects.
@MainActor
open class DictationSessionModel: ObservableObject {
    @Published public var isRecording = false
    @Published public var isMicTesting = false
    @Published public var isTranscribing = false
    @Published public var micLevel = 0.0
    @Published public var status: String
    @Published public var latestAudioURL: URL?
    @Published public var microphonePermission: MicrophonePermission.State = .undetermined
    @Published public var transcripts: [TranscriptRow] = []
    @Published public private(set) var isHydratingTranscripts = true
    @Published public var modelRequiredForDictation = false
    @Published public private(set) var advancedCleanupEnabled: Bool
    @Published public private(set) var aiPolishEnabled: Bool

    public var recordingStartedAt: CFAbsoluteTime?
    public var currentSessionID: String?

    public var recordingElapsedSeconds: TimeInterval {
        guard let started = recordingStartedAt else { return 0 }
        return max(0, CFAbsoluteTimeGetCurrent() - started)
    }

    public let meterPoll = MicrophoneLevelMeter()
    public let micTestMeter = MicrophoneLevelMeter()
    public let micTest = MicrophoneTestRecorder()
    public let transcriptHistory: TranscriptHistory

    private let ledger: TranscriptLedger
    private let recorder: any SystemSurfaceRecorder
    private let deviceSource: TranscriptDeviceSource
    private let checkpoints: RecordingCheckpointStore
    private let savedAudio: SavedAudioStore
    private let activeRecordingSessionIDs: @MainActor () -> Set<String>

    /// `activeRecordingSessionIDs` names the journals still being written; recovery must not
    /// take those.
    public init(
        status: String,
        ledger: TranscriptLedger,
        history: TranscriptHistory,
        recorder: any SystemSurfaceRecorder,
        deviceSource: TranscriptDeviceSource,
        checkpoints: RecordingCheckpointStore,
        savedAudio: SavedAudioStore,
        activeRecordingSessionIDs: @escaping @MainActor () -> Set<String>
    ) {
        self.status = status
        self.ledger = ledger
        advancedCleanupEnabled = ledger.advancedCleanupEnabled
        aiPolishEnabled = ledger.aiPolishEnabled
        transcriptHistory = history
        self.recorder = recorder
        self.deviceSource = deviceSource
        self.checkpoints = checkpoints
        self.savedAudio = savedAudio
        self.activeRecordingSessionIDs = activeRecordingSessionIDs
    }

    // MARK: Capture

    public func startCapture() async throws {
        try await recorder.startFromSystemSurface(source: "in_app_button")
    }

    public func stopCapture(source: String) async throws {
        _ = try await recorder.stopAndCopyFromSystemSurface(source: source)
    }

    public func cancelCapture() async throws {
        try await recorder.cancelFromSystemSurface(source: "in_app_cancel")
    }

    public func recoverJournaledAudio() async -> URL? {
        await checkpoints.recoverInterrupted(excluding: activeRecordingSessionIDs(), into: savedAudio)
    }

    // MARK: Polish preferences

    /// Saves the cleanup switch, which also sets the ledger's polish mode, then reloads the history
    /// so its rows are reworded.
    public func setAdvancedCleanupEnabled(_ enabled: Bool) {
        advancedCleanupEnabled = enabled
        ledger.saveAdvancedCleanupEnabled(enabled)
        Task { await rehydrateRecentTranscripts() }
    }

    public func setAIPolishEnabled(_ enabled: Bool) {
        aiPolishEnabled = enabled
        ledger.saveAIPolishEnabled(enabled)
    }

    // MARK: History

    public var latestSavedTranscript: String { ledger.latestTranscript }
    public var latestSavedTranscriptID: UUID? { ledger.latestTranscriptRecordID }

    public func containsTranscript(id: UUID) -> Bool {
        transcripts.contains { $0.id == id }
    }

    /// Shows a just-saved transcript ahead of the reload that will confirm it.
    public func insertTranscript(id: UUID, text: String, engine: TranscriptEngineTag) {
        transcripts.insert(
            TranscriptRow(id: id, text: text, createdAt: Date(), source: deviceSource, engine: engine.rawValue),
            at: 0
        )
    }

    public func rehydrateRecentTranscripts(
        mutationOrigin: TranscriptLibraryMutationOrigin = .hydration
    ) async {
        let records = await transcriptHistory.reload(
            mutationOrigin: mutationOrigin,
            onHydrating: { [self] in setTranscriptHydrationState($0) }
        )
        guard let records else { return }
        transcripts = records.map(TranscriptRow.init)
    }

    public func reloadTranscripts() async {
        await rehydrateRecentTranscripts()
    }

    public func setTranscriptHydrationState(_ hydrating: Bool) {
        isHydratingTranscripts = hydrating
    }

    public func removeTranscriptRows(_ ids: Set<UUID>) {
        transcripts.removeAll { ids.contains($0.id) }
    }

    // MARK: Deferred work

    /// Runs work handed over by another device only while idle, publishes the status, then
    /// reloads the history it may have added to.
    public func runDeferredWork(
        queuedStatus: String,
        process: @MainActor () async -> String,
        publish: @MainActor (_ status: String, _ ran: Bool) -> Void
    ) async {
        let outcome = await DictationDeferredWork.runWhenIdle(
            isRecording: isRecording,
            isTranscribing: isTranscribing,
            queuedStatus: queuedStatus,
            process: process
        )
        publish(outcome.status, outcome.ran)
        guard outcome.ran else { return }
        await rehydrateRecentTranscripts()
    }
}
#endif
