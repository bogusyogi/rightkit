#if os(watchOS)
@preconcurrency import AVFoundation
import Combine
import Foundation
import WatchKit
import WidgetKit

/// Records on the watch, finalizes without losing audio & hands finished files to
/// `WatchCaptureTransfer`. Views, wording & identifiers stay with the host.
@MainActor
public final class WatchCaptureController: ObservableObject {
    @Published public private(set) var isRecording = false
    @Published public private(set) var meterLevels: [Double] = Array(repeating: 0, count: 17)
    @Published public private(set) var startedAt: Date?
    @Published public private(set) var recordings: [WatchCaptureRecording] = []
    @Published public private(set) var errorMessage: String?
    @Published public private(set) var transferStatus: WatchTransferStatus = .idle
    @Published public private(set) var pendingTransferCount = 0
    @Published public private(set) var unsentItems: [WatchPendingItem] = []
    @Published public private(set) var processingResult: WatchProcessingResult?
    @Published public private(set) var availableModes: [WatchCaptureMode] = []
    @Published public private(set) var selectedModeID: String?

    private let configuration: WatchCaptureConfiguration
    public let transfer: WatchCaptureTransfer
    private let journal: WatchCaptureJournal
    private let library: WatchCaptureLibrary
    private var recorder: AVAudioRecorder?
    /// Set once the recorder runs; unlike `startedAt` it does not move with the wall clock.
    private var recordingSince: ContinuousClock.Instant?
    private var currentID: UUID?
    private var isStarting = false
    private var meterTimer: Timer?
    private var meterSampleCount = 0
    private var sceneIsActive = false
    private var durationWarningSent = false
    private var durationCapStopScheduled = false
    private var durationWarningTask: Task<Void, Never>?
    private var durationCapTask: Task<Void, Never>?
    private var isLuminanceReduced = false
    private var audioSessionObservers: [NSObjectProtocol] = []
    private let modeStore: WatchCaptureModeStore

    public init(configuration: WatchCaptureConfiguration, transfer: WatchCaptureTransfer) {
        self.configuration = configuration
        self.transfer = transfer
        journal = WatchCaptureJournal(keys: configuration.keys)
        library = WatchCaptureLibrary(keys: configuration.keys, directoryName: configuration.directoryName)
        modeStore = WatchCaptureModeStore(keys: configuration.keys)
        if let restored = library.load() { recordings = restored }
        recoverPendingFinalization()
        if let saved = journal.loadProcessingResult() {
            if journal.latestRecordingID() == nil {
                if let id = UUID(uuidString: saved.recordingID) {
                    journal.rememberLatestRecordingID(id)
                }
            }
            if journal.latestRecordingID() != saved.recordingID {
                journal.clearProcessingResult(recordingID: saved.recordingID)
            } else {
                processingResult = WatchProcessingResult(
                    recordingID: saved.recordingID,
                    succeeded: saved.succeeded,
                    message: saved.message,
                    preview: saved.preview
                )
            }
        }
        configuration.stateStore?.setRecording(false)
        availableModes = modeStore.modes
        selectedModeID = modeStore.selectedModeID
        installAudioSessionObservers()
        transfer.onStateChange = { [weak self] snapshot in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.transferStatus = snapshot.status
                self.pendingTransferCount = snapshot.pendingCount
                self.unsentItems = self.transfer.pendingItems()
                self.configuration.stateStore?.setPendingCount(snapshot.pendingCount)
                self.pruneMissingRecordings()
                self.reloadWidgets()
            }
        }
        transfer.onModesChange = { [weak self] modes in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.availableModes = modes
                self.selectedModeID = self.modeStore.selectedModeID
            }
        }
        transfer.onProcessingResult = { [weak self] result in
            Task { @MainActor [weak self] in
                guard let self,
                      self.currentID == nil,
                      !self.isStarting,
                      self.journal.latestRecordingID() == result.recordingID else { return }
                self.processingResult = result
            }
        }
        transfer.activate()
        applyTransferSnapshot(transfer.snapshot)
    }

    private func record(_ event: String, fields: [String: Any] = [:]) {
        configuration.telemetry.record(event, fields)
    }

    private func reloadWidgets() {
        guard let kind = configuration.widgetKind else { return }
        WidgetCenter.shared.reloadTimelines(ofKind: kind)
    }

    private func failure(_ kind: WatchCaptureError.Kind) -> WatchCaptureError {
        WatchCaptureError(kind, messages: configuration.messages)
    }

    public func toggle(source: String) async throws {
        if isRecording {
            try await stop(source: source)
        } else {
            try await start(source: source)
        }
    }

    public func start(source: String) async throws {
        guard !isRecording, !isStarting else { return }
        guard transfer.admitsNewRecording() else {
            errorMessage = failure(.storageFull).localizedDescription
            throw failure(.storageFull)
        }
        isStarting = true
        defer { isStarting = false }
        record("recording_start_requested", fields: ["source": source])
        errorMessage = nil
        processingResult = nil
        journal.clearProcessingResult()
        durationWarningSent = false
        durationCapStopScheduled = false
        transfer.sendWakeHint(phase: "started")
        guard await requestMicrophonePermission() else {
            record("recording_permission_denied", fields: ["source": source])
            errorMessage = failure(.microphonePermission).localizedDescription
            throw failure(.microphonePermission)
        }

        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.record, mode: .default)
            try await activateAudioSession(session, source: source)

            let id = UUID()
            let start = Date()
            let fileURL = try recordingDirectory().appendingPathComponent(fileName(id: id, date: start))
            let settings: [String: Any] = [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 16_000,
                AVNumberOfChannelsKey: 1,
                AVEncoderBitRateKey: 32_000,
                AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue,
            ]
            let nextRecorder = try AVAudioRecorder(url: fileURL, settings: settings)
            nextRecorder.isMeteringEnabled = true
            nextRecorder.prepareToRecord()
            guard nextRecorder.record(forDuration: configuration.delivery.maximumDuration) else {
                throw failure(.startFailed)
            }

            recorder = nextRecorder
            recordingSince = ContinuousClock.now
            currentID = id
            startedAt = start
            isRecording = true
            // Until it is stopped: an app that ends meanwhile finds the file again at the next launch.
            journal.savePendingFinalization(WatchFinalizationRecord(
                id: id, fileName: fileURL.lastPathComponent, startedAt: start, duration: 0
            ))
            configuration.stateStore?.setRecording(true, startedAt: start)
            reloadWidgets()
            let delivery = configuration.delivery
            durationWarningTask = Task { @MainActor [weak self] in
                do {
                    try await Task.sleep(nanoseconds: UInt64(delivery.warningDuration * 1_000_000_000))
                    guard let self, self.isRecording, !self.durationWarningSent else { return }
                    self.durationWarningSent = true
                    record("recording_duration_warning", fields: [
                        "duration_ms": Int(configuration.delivery.warningDuration * 1_000),
                        "warning_ms": Int(configuration.delivery.warningDuration * 1_000),
                    ])
                    WKInterfaceDevice.current().play(.notification)
                } catch { }
            }
            durationCapTask = Task { @MainActor [weak self] in
                do {
                    try await Task.sleep(nanoseconds: UInt64(delivery.maximumDuration * 1_000_000_000))
                    guard let self, self.isRecording, !self.durationCapStopScheduled else { return }
                    self.durationCapStopScheduled = true
                    do { try await self.stop(source: "watch_duration_cap") }
                    catch { self.reportStopError(error) }
                } catch { }
            }
            startMetering()
            record("recording_started", fields: [
                "source": source,
                "recording_id": id.uuidString,
            ])
            WKInterfaceDevice.current().play(.start)
        } catch {
            await deactivateAudioSession()
            errorMessage = failure(.startFailed).localizedDescription
            record("recording_start_failed", fields: [
                "source": source,
                "error": error.localizedDescription,
                "error_type": String(reflecting: type(of: error)),
            ])
            throw error
        }
    }

    public func stop(source: String) async throws {
        guard let recorder, let id = currentID, let startedAt else {
            record("recording_stop_failed", fields: [
                "source": source,
                "reason": "recorder_unavailable",
            ])
            throw failure(.recorderUnavailable)
        }
        record("recording_stop_requested", fields: [
            "source": source,
            "recording_id": id.uuidString,
        ])
        let clock = recordingSince.map { (ContinuousClock.now - $0) / .seconds(1) }
            ?? Date().timeIntervalSince(startedAt)
        let fileURL = recorder.url
        journal.savePendingFinalization(WatchFinalizationRecord(
            id: id,
            fileName: fileURL.lastPathComponent,
            startedAt: startedAt,
            duration: WatchCaptureLength(file: nil, clock: clock)
                .reported(maximum: configuration.delivery.maximumDuration)
        ))
        recorder.stop()
        await finishCapture()

        let length = WatchCaptureLength(file: WatchCaptureLength.seconds(in: fileURL), clock: clock)
        let duration = length.reported(maximum: configuration.delivery.maximumDuration)
        guard !length.isTooShort(minimum: configuration.delivery.minimumDuration) else {
            try? FileManager.default.removeItem(at: fileURL)
            journal.clearPendingFinalization(id: id)
            errorMessage = failure(.tooShort).localizedDescription
            record("recording_discarded_too_short", fields: [
                "source": source,
                "recording_id": id.uuidString,
                "duration_ms": Int(duration * 1_000),
            ])
            WKInterfaceDevice.current().play(.failure)
            throw failure(.tooShort)
        }

        let attributes: [FileAttributeKey: Any]
        do {
            attributes = try FileManager.default.attributesOfItem(atPath: fileURL.path)
        } catch {
            errorMessage = configuration.messages.metadataUnavailable
            record("recording_finalization_deferred", fields: [
                "source": source,
                "recording_id": id.uuidString,
                "error": error.localizedDescription,
            ])
            throw error
        }
        let byteCount = (attributes[.size] as? NSNumber)?.int64Value ?? 0
        let recording = WatchCaptureRecording(
            id: id,
            fileName: fileURL.lastPathComponent,
            startedAt: startedAt,
            duration: duration,
            byteCount: byteCount
        )
        recordings.insert(recording, at: 0)
        persistManifest()
        journal.rememberLatestRecordingID(id)
        transfer.enqueue(recording: recording, fileURL: fileURL)
        journal.clearPendingFinalization(id: id)
        transfer.sendWakeHint(phase: "stopped")
        record("recording_stopped", fields: [
            "source": source,
            "recording_id": id.uuidString,
            "duration_ms": Int(duration * 1_000),
            "bytes": byteCount,
        ])

        WKInterfaceDevice.current().play(.stop)
    }

    public func cancel(source: String) async throws {
        guard let recorder, let id = currentID else { return }
        let fileURL = recorder.url
        // First, so that a cancelled recording is never sent, whatever happens next.
        journal.clearPendingFinalization(id: id)
        recorder.stop()
        await finishCapture()
        do {
            if FileManager.default.fileExists(atPath: fileURL.path) {
                try FileManager.default.removeItem(at: fileURL)
            }
            errorMessage = nil
            transfer.sendWakeHint(phase: "cancelled")
            record("recording_cancelled", fields: [
                "source": source, "recording_id": id.uuidString,
            ])
            WKInterfaceDevice.current().play(.stop)
        } catch {
            errorMessage = configuration.messages.cleanupFailed
            throw error
        }
    }

    private func startMetering() {
        meterTimer?.invalidate()
        meterSampleCount = 0
        meterLevels = Array(repeating: 0, count: 17)
        guard sceneIsActive, !isLuminanceReduced else { return }
        let timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.sceneIsActive, !self.isLuminanceReduced,
                      self.isRecording, let recorder = self.recorder else { return }
                recorder.updateMeters()
                let power = recorder.averagePower(forChannel: 0)
                let level = WatchCaptureMeter.level(powerDB: power)
                self.meterLevels = WatchCaptureMeter.levels(level: level)
                self.meterSampleCount += 1
            }
        }
        meterTimer = timer
        RunLoop.main.add(timer, forMode: .common)
    }

    private func finishCapture() async {
        durationWarningTask?.cancel()
        durationWarningTask = nil
        durationCapTask?.cancel()
        durationCapTask = nil
        meterTimer?.invalidate()
        meterTimer = nil
        meterLevels = Array(repeating: 0, count: 17)
        self.recorder = nil
        recordingSince = nil
        currentID = nil
        self.startedAt = nil
        isRecording = false
        configuration.stateStore?.setRecording(false)
        reloadWidgets()
        durationCapStopScheduled = false
        await deactivateAudioSession()
    }

    public func setSceneActive(_ active: Bool) {
        sceneIsActive = active
        if active, isRecording, !isLuminanceReduced {
            startMetering()
        } else if !active {
            meterTimer?.invalidate()
            meterTimer = nil
            meterLevels = Array(repeating: 0, count: 17)
        }
    }

    public func setLuminanceReduced(_ reduced: Bool) {
        isLuminanceReduced = reduced
        if reduced {
            meterTimer?.invalidate()
            meterTimer = nil
            meterLevels = Array(repeating: 0, count: 17)
        } else if sceneIsActive, isRecording {
            startMetering()
        }
    }

    public func reportStopError(_ error: Error) {
        errorMessage = error.localizedDescription
    }

    public func clearError() {
        errorMessage = nil
    }

    public func selectMode(_ modeID: String?) {
        modeStore.selectedModeID = modeID
        selectedModeID = modeStore.selectedModeID
    }

    private func applyTransferSnapshot(_ snapshot: WatchTransferSnapshot) {
        transferStatus = snapshot.status
        pendingTransferCount = snapshot.pendingCount
        unsentItems = transfer.pendingItems()
        configuration.stateStore?.setPendingCount(snapshot.pendingCount)
    }

    private func requestMicrophonePermission() async -> Bool {
        switch AVAudioApplication.shared.recordPermission {
        case .granted:
            return true
        case .denied:
            return false
        case .undetermined:
            return await AVAudioApplication.requestRecordPermission()
        @unknown default:
            return false
        }
    }

    private func activateAudioSession(_ session: AVAudioSession, source: String) async throws {
        record("audio_session_activation_requested", fields: [
            "source": source,
        ])

        if #available(watchOS 27.0, *) {
            let activated: Bool
            do {
                activated = try await session.activate(options: [])
            } catch {
                record("audio_session_activation_failed", fields: [
                    "source": source,
                    "api": "async_watchos27",
                    "error": error.localizedDescription,
                    "error_type": String(reflecting: type(of: error)),
                ])
                throw error
            }
            record("audio_session_activation_completed", fields: [
                "source": source,
                "api": "async_watchos27",
                "activated": activated,
            ])
            guard activated else {
                record("audio_session_activation_failed", fields: [
                    "source": source,
                    "api": "async_watchos27",
                    "reason": "returned_false",
                ])
                throw failure(.startFailed)
            }
        } else {
            do {
                try session.setActive(true)
            } catch {
                record("audio_session_activation_failed", fields: [
                    "source": source,
                    "api": "set_active_legacy",
                    "error": error.localizedDescription,
                    "error_type": String(reflecting: type(of: error)),
                ])
                throw error
            }
            record("audio_session_activation_completed", fields: [
                "source": source,
                "api": "set_active_legacy",
                "activated": true,
            ])
        }
    }

    private func deactivateAudioSession() async {
        let session = AVAudioSession.sharedInstance()
        if #available(watchOS 27.0, *) {
            do {
                let deactivated = try await session.deactivate(options: [.notifyOthersOnDeactivation])
                record("audio_session_deactivation_completed", fields: [
                    "api": "async_watchos27",
                    "deactivated": deactivated,
                ])
                if !deactivated {
                    record("audio_session_deactivation_failed", fields: [
                        "api": "async_watchos27",
                        "reason": "returned_false",
                    ])
                }
            } catch {
                record("audio_session_deactivation_failed", fields: [
                    "api": "async_watchos27",
                    "error": error.localizedDescription,
                    "error_type": String(reflecting: type(of: error)),
                ])
            }
        } else {
            do {
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                record("audio_session_deactivation_completed", fields: [
                    "api": "set_active_legacy",
                    "deactivated": true,
                ])
            } catch {
                record("audio_session_deactivation_failed", fields: [
                    "api": "set_active_legacy",
                    "error": error.localizedDescription,
                    "error_type": String(reflecting: type(of: error)),
                ])
            }
        }
    }

    private func installAudioSessionObservers() {
        let center = NotificationCenter.default
        let session = AVAudioSession.sharedInstance()
        let telemetry = configuration.telemetry
        if #available(watchOS 27.0, *) {
            audioSessionObservers.append(
                center.addObserver(
                    forName: AVAudioSession.didBecomeActiveNotification,
                    object: session,
                    queue: nil
                ) { _ in
                    telemetry.record("audio_session_lifecycle", [
                        "event": "did_become_active",
                        "state": "active",
                        "source": "notification",
                        "outcome": "observed",
                    ])
                }
            )
            audioSessionObservers.append(
                center.addObserver(
                    forName: AVAudioSession.didBecomeInactiveNotification,
                    object: session,
                    queue: nil
                ) { [weak self] notification in
                    let present = notification.userInfo?[AVAudioSession.deactivationContextKey] != nil
                    let context = notification.userInfo?[AVAudioSession.deactivationContextKey]
                        as? AVAudioSession.DeactivationContext
                    let sourceCode: (any Sendable)? = context?.source.rawValue
                    let hasInterruption = context.map { $0.interruptionContext != nil }
                    let system = context?.source == .system
                    Task { @MainActor [weak self] in
                        await self?.handleAudioSessionDidBecomeInactive(
                            contextPresent: present, sourceCode: sourceCode,
                            interruptionContextPresent: hasInterruption, wasSystemDeactivation: system)
                    }
                }
            )
            audioSessionObservers.append(
                center.addObserver(
                    forName: AVAudioSession.resumptionRecommendationNotification,
                    object: session,
                    queue: nil
                ) { notification in
                    var recommendation = "unknown"
                    if let context = notification.userInfo?[AVAudioSession.resumptionContextKey]
                        as? AVAudioSession.ResumptionContext {
                        recommendation = context.recommendation.rawValue == 1
                            ? "should_resume"
                            : "should_not_resume"
                    }
                    telemetry.record("audio_session_lifecycle", [
                        "event": "resumption_recommendation",
                        "state": "unknown",
                        "source": "notification",
                        "outcome": recommendation,
                        "recommendation": recommendation,
                    ])
                }
            )
        } else {
            audioSessionObservers.append(
                center.addObserver(
                    forName: AVAudioSession.interruptionNotification,
                    object: session,
                    queue: nil
                ) { [weak self] notification in
                    let typeValue = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                    Task { @MainActor [weak self] in
                        await self?.handleLegacyInterruption(typeValue: typeValue)
                    }
                }
            )
        }
    }

    @available(watchOS 27.0, *)
    private func handleAudioSessionDidBecomeInactive(
        contextPresent: Bool,
        sourceCode: (any Sendable)?,
        interruptionContextPresent: Bool?,
        wasSystemDeactivation: Bool
    ) async {
        var fields: [String: Any] = [
            "event": "did_become_inactive",
            "state": "inactive",
            "source": "notification",
            "outcome": "observed",
            "deactivation_context_present": contextPresent,
        ]
        if let sourceCode { fields["deactivation_source_code"] = sourceCode }
        if let interruptionContextPresent { fields["interruption_context_present"] = interruptionContextPresent }
        record("audio_session_lifecycle", fields: fields)

        guard wasSystemDeactivation, isRecording else { return }
        do {
            try await stop(source: "audio_session_inactive")
        } catch {
            reportStopError(error)
        }
    }

    private func handleLegacyInterruption(typeValue: UInt?) async {
        guard isRecording else { return }
        guard typeValue == AVAudioSession.InterruptionType.began.rawValue else { return }
        record("audio_session_lifecycle", fields: [
            "event": "interruption_began",
            "state": "inactive",
            "source": "notification",
            "outcome": "observed",
        ])
        do {
            try await stop(source: "audio_session_interruption")
        } catch {
            reportStopError(error)
        }
    }

    public func refreshTransferState() {
        transfer.refresh()
    }

    public func recordingDirectory() throws -> URL {
        try library.directory()
    }

    private func fileName(id: UUID, date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        return "\(configuration.fileNamePrefix)-\(formatter.string(from: date).replacingOccurrences(of: ":", with: "-"))-\(id.uuidString.prefix(8)).m4a"
    }

    private func recoverPendingFinalization() {
        library.recover(
            into: &recordings,
            maximumDuration: configuration.delivery.maximumDuration,
            enqueue: { transfer.enqueue(recording: $0, fileURL: $1) },
            record: { record($0, fields: $1) }
        )
    }

    private func persistManifest() {
        library.persist(recordings)
    }

    private func pruneMissingRecordings() {
        guard let directory = try? recordingDirectory() else { return }
        let retained = recordings.filter { recording in
            let fileURL = directory.appendingPathComponent(recording.fileName)
            return FileManager.default.fileExists(atPath: fileURL.path)
                || transfer.isPending(recordingID: recording.id)
        }
        guard retained.count != recordings.count else { return }
        recordings = retained
        persistManifest()
    }
}
#endif
