#if os(iOS)
import Foundation
import os
import RightKitAudio
import RightKitSpeech
import RightKitStore
import RightKitVoiceCommand

/// A ``DictationEngineCaptureOwner`` that shares its recording with the app's extensions through an
/// App Group: the state snapshot, the command queue and the single recording lease.
///
/// The host subclasses it, conforms the subclass to ``DictationSpeechCaptureHost``,
/// `RecordingSessionHost`, `RecordingMonitorHost` and `DictationCommandHost`, and calls
/// ``connectRecordingHosts(_:)`` in its initializer.
@MainActor
open class DictationSharedCaptureOwner<CommandKind>: DictationEngineCaptureOwner<CommandKind>
where CommandKind: RawRepresentable & Equatable & Sendable, CommandKind.RawValue == String {
    public let sharedStore: TranscriptLedger
    public let snapshotStore: DictationStateStore
    public let commandQueue: DictationCommandQueue
    private let group: AppGroupConfiguration
    private let ownerTTL: TimeInterval
    private let record: @Sendable (String, [String: Any]) -> Void
    private let recordLaunch: @Sendable (String, [String: Any]) -> Void
    private let appActivity: @MainActor () -> Bool

    public init(
        sharedStore: TranscriptLedger,
        snapshotStore: DictationStateStore,
        commandQueue: DictationCommandQueue,
        group: AppGroupConfiguration,
        ownerTTL: TimeInterval,
        monitorPolicy: RecordingMonitorPolicy,
        longFormLifecycle: LongFormRecordingLifecycle,
        keywordCommandDetector: KeywordCommandDetector<CommandKind>,
        logger: Logger,
        record: @escaping @Sendable (String, [String: Any]) -> Void,
        recordLaunch: @escaping @Sendable (String, [String: Any]) -> Void,
        isAppActive: @escaping @MainActor () -> Bool,
        didDeactivate: @escaping @MainActor () -> Void
    ) {
        self.sharedStore = sharedStore
        self.snapshotStore = snapshotStore
        self.commandQueue = commandQueue
        self.group = group
        self.ownerTTL = ownerTTL
        self.record = record
        self.recordLaunch = recordLaunch
        appActivity = isAppActive
        super.init(
            sessionEngine: RecordingSessionEngine(
                logger: logger,
                errorPolicy: .captureRecovery,
                record: record,
                recordLaunch: recordLaunch,
                isAppActive: isAppActive,
                makeCapture: { retainingCapture(record: record) },
                didDeactivate: didDeactivate
            ),
            recordingMonitor: RecordingMonitor(policy: monitorPolicy, logger: logger, record: record),
            longFormLifecycle: longFormLifecycle,
            keywordCommandDetector: keywordCommandDetector
        )
    }

    /// Without this the meter, the duration limit and audio-session events never reach the owner.
    public func connectRecordingHosts(_ host: any RecordingSessionHost & RecordingMonitorHost) {
        recordingMonitor.host = host
        sessionEngine.host = host
        sessionEngine.installObservers()
    }

    public func setStartCompletion(_ completion: @escaping (String) -> Void) {
        startCompletion = completion
    }

    public func setStopCompletion(_ completion: @escaping (DictationTerminalOutcome<TranscriptEngineTag>) -> Void) {
        stopCompletion = completion
    }

    // MARK: State

    public var isRecording: Bool { capture != nil && sessionID != nil }
    public var recordingSessionID: String? { sessionID }
    public var activeCapture: WarmAudioCapture? { capture }
    public var recordingStartedAt: Date? { startedAt }
    public var meterReading: RecordingMeterReading? { capture?.meterReading }
    public var isAppActive: Bool { appActivity() }
    public var microphoneAccess: DictationMicrophoneAccess { .system }
    public func startFailureFields(_ error: Error) -> [String: Any] { RecordingAudioPolicy.startFailureFields() }

    public var controlState: RecordingControlState { sharedControlState }

    public var sharedControlState: RecordingControlState {
        RecordingStateResolver.resolve(
            snapshot: snapshotStore.snapshot,
            ownerLease: AppGroupOwnerLease.load(group),
            leaseTTL: ownerTTL,
            localIsRecording: isRecording,
            localSessionID: sessionID
        )
    }

    public func trace(_ event: String, _ fields: [String: Any]) { record(event, fields) }
    public func traceLaunch(_ event: String, _ fields: [String: Any]) { recordLaunch(event, fields) }

    // MARK: Shared storage

    public var isSharedStorageAvailable: Bool { sharedStore.isAvailable }
    public var latestTranscript: String { sharedStore.latestTranscript }
    public var latestTranscriptID: UUID? { sharedStore.latestTranscriptRecordID }

    @discardableResult
    public func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) -> Bool {
        snapshotStore.write(mutate)
    }

    public func persistMicLevel(_ level: Double) -> Bool {
        snapshotStore.write { snap in
            snap.micLevel = level
        }
    }

    // MARK: Ownership

    public var ownerHandle: String { RecordingOwnership.processHandle }

    public func readOwner() -> String? {
        RecordingOwnership.liveOwner(of: AppGroupOwnerLease.load(group), ttl: ownerTTL)
    }

    public func isOwnedByOtherProcess() -> Bool {
        RecordingOwnership.isOtherProcess(readOwner(), handle: ownerHandle)
    }

    public func clearOwner() {
        ownerClaim().release()
    }

    public func ownerClaim() -> RecordingOwnerClaim {
        RecordingOwnerClaim(configuration: group, ttl: ownerTTL, owner: ownerHandle, record: record)
    }

    // MARK: Commands

    public var commandSessionID: String? { sessionID }
    public var hasCancellableWork: Bool { sessionID != nil || startLifecycleTask != nil || finalizationTask != nil }
    public func claimCommands() -> [DictationCommand] { commandQueue.claimAll() }
    public func acknowledgeCommands(_ requestIDs: [UUID]) { commandQueue.acknowledge(requestIDs) }
    public func traceCommand(_ event: String, fields: [String: Any]) { record(event, fields) }
}

extension DictationSharedCaptureOwner {
    /// The command host's write, which has no result.
    public func writeSnapshot(_ mutate: (inout DictationSnapshot) -> Void) { _ = snapshotStore.write(mutate) }
}

/// The one capture instance keeps every sample and reports its runtime events to the trace.
private func retainingCapture(record: @escaping @Sendable (String, [String: Any]) -> Void) -> WarmAudioCapture {
    var configuration = WarmAudioCapture.Configuration(
        retainSamples: true,
        rebuildOnConfigurationChange: false
    )
    configuration.runtimeEventSink = { event in
        let line = event.trace
        record(line.name, line.fields)
    }
    return WarmAudioCapture(configuration: configuration)
}

/// A ``DictationEngineCaptureOwnerState`` that holds the App Group recording lease.
@MainActor
public protocol DictationSharedCaptureOwnerState: DictationEngineCaptureOwnerState {
    func ownerClaim() -> RecordingOwnerClaim
}

extension DictationSharedCaptureOwner: DictationSharedCaptureOwnerState {}

extension DictationSpeechCaptureHost where Self: DictationSharedCaptureOwnerState {
    public func writeOwner() throws {
        try RecordingOwnership.claim(
            ownerClaim(),
            sessionID: sessionID,
            heldByAnother: { error(for: .anotherOwnerActive(ownerProcessID: $0)) },
            unavailable: error(for: .storageUnavailable)
        )
    }

    public func renewOwnerLease() throws { try writeOwner() }

    public func startFromSystemSurface(source: String) async throws {
        try await DictationCapturePipeline.start(self, source: source)
    }

    @discardableResult
    public func stopAndCopyFromSystemSurface(source: String) async throws -> String {
        try await DictationCapturePipeline.stop(self, source: source)
    }

    public func cancelFromSystemSurface(source: String) async throws {
        try await DictationCapturePipeline.cancel(self, source: source)
    }

    public func toggle(source: String) async throws {
        try await DictationCapturePipeline.toggle(self, source: source)
    }

    public func finishRecording(source: String) async {
        await DictationCapturePipeline.finishFromSystem(self, source: source)
    }

    public func stopRecording(source: String) async throws {
        _ = try await stopAndCopyFromSystemSurface(source: source)
    }

    public func cancelRecording(source: String) async throws {
        try await cancelFromSystemSurface(source: source)
    }

    public func startDictation(source: String) async throws { try await startFromSystemSurface(source: source) }
    public func stopDictation(source: String) async throws { _ = try await stopAndCopyFromSystemSurface(source: source) }
    public func cancelDictation(source: String) async throws { try await cancelFromSystemSurface(source: source) }
}

extension DictationCommandHost where Self: DictationSpeechCaptureHost {
    /// Runs every queued command against this owner.
    public func consumeSharedCommands() async {
        await DictationCommandRunner.drain(self)
    }
}
#endif
