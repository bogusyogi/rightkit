import Foundation
import os
import RightKitStore

/// Start, stop and cancel of one recording. A session ID and a generation number guard every
/// suspension point, so a cancel or a newer session makes older work give up.
@MainActor
public enum DictationCapturePipeline {
    // MARK: Start

    public static func start<H: DictationCaptureHost>(_ host: H, source: String) async throws {
        guard host.startLifecycleTask == nil, !host.cancellationInProgress else { throw host.error(for: .busy) }
        host.traceLaunch("record_start_task_queued", ["source": source])
        let work: @MainActor @Sendable () async throws -> Void = { [weak host] in
            guard let host else { throw CancellationError() }
            try await performStart(host, source: source)
        }
        let task: Task<Void, Error>
        #if compiler(>=6.2)
        if #available(iOS 26.0, macOS 26.0, watchOS 26.0, *) {
            task = Task.immediate { @MainActor in try await work() }
        } else {
            task = Task { @MainActor in try await work() }
        }
        #else
        task = Task { @MainActor in try await work() }
        #endif
        host.startLifecycleTask = task
        defer { host.startLifecycleTask = nil }
        try await task.value
    }

    private static func performStart<H: DictationCaptureHost>(_ host: H, source: String) async throws {
        let requestedAt = DispatchTime.now()
        func traceStartStage(_ stage: String) {
            host.traceLaunch("record_start_stage", [
                "stage": stage,
                "source": source,
                "session_id": host.sessionID ?? "none",
                "elapsed_ms": elapsedMs(since: requestedAt),
            ])
        }
        let logger = host.capturePolicy.logger
        traceStartStage("entered")
        guard !Task.isCancelled, !host.cancellationInProgress else { throw CancellationError() }
        guard host.isSharedStorageAvailable else {
            logger.fault("record_start_refused_shared_store_unavailable source=\(source, privacy: .public)")
            throw host.error(for: .storageUnavailable)
        }
        host.trace("coordinator_start_requested", ["source": source])
        if !host.isOwnedByOtherProcess(), !host.isRecording {
            host.discardPendingShortcut()
            await host.removeOrphanSurfaces()
        }
        guard !host.isOwnedByOtherProcess() else {
            throw host.error(for: .anotherOwnerActive(ownerProcessID: host.readOwner() ?? "unknown"))
        }
        if host.sessionID != nil { throw host.error(for: .alreadyRecording) }
        traceStartStage("ownership_checked")

        if host.needsLocalModel() {
            host.trace("coordinator_model_missing_bounce", ["source": source])
            throw host.error(for: .modelRequired)
        }
        traceStartStage("model_readiness_checked")

        switch host.microphoneAccess {
        case .undetermined:
            host.trace("coordinator_mic_undetermined_bounce", ["source": source])
            throw host.error(for: .permissionUndetermined)
        case .denied:
            host.trace("coordinator_mic_denied", ["source": source])
            throw host.error(for: .permissionDenied)
        case .granted:
            break
        }

        let newSessionID = UUID().uuidString
        host.sessionID = newSessionID
        host.recordingGeneration &+= 1
        let generation = host.recordingGeneration
        host.incrementalDecodeTask?.cancel()
        host.incrementalDecodeTask = nil
        host.startedAt = Date()
        if !host.isAppActive {
            host.pauseMedia(sessionID: newSessionID, source: source)
        }
        traceStartStage("media_policy_checked")

        do {
            guard host.writeSnapshot({ snap in
                snap.phase = .starting
                snap.sessionID = newSessionID
                snap.startedAt = Date()
                snap.resultID = nil
                snap.errorCode = nil
            }) else {
                throw host.error(for: .storageUnavailable)
            }
            traceStartStage("starting_snapshot_written")
            try host.writeOwner()
            let capture = try await host.startCapture(source: source) {
                let surfaceAt = DispatchTime.now()
                try await ensureSurface(host, source: source, sessionID: newSessionID)
                try requireCurrent(host, newSessionID, generation)
                host.trace("record_setup_phase", [
                    "stage": "recording_surface", "source": source,
                    "elapsed_ms": elapsedMs(since: surfaceAt),
                ])
            }
            do {
                try requireCurrent(host, newSessionID, generation)
            } catch {
                host.stopCapture(capture)
                if host.sessionID == nil { host.releaseRecordingAudio() }
                throw error
            }
            host.capture = capture
            traceStartStage("decoder_reset_requested")
            await host.resetDecoder(generation: generation)
            traceStartStage("decoder_reset_completed")
            try requireCurrent(host, newSessionID, generation)
            host.warmDecoder()
            host.capturedSamples = []
            host.recordingURL = nil
            host.clearPendingSpokenCommand()
            host.attachCapture(capture, sessionID: newSessionID, generation: generation)
            host.setRecordingActive(true)
            guard host.writeSnapshot({ snap in
                snap.phase = .recording
            }) else {
                throw host.error(for: .storageUnavailable)
            }
            host.startMeterLoop()
            host.scheduleRecordingLimit()
            host.didStart(sessionID: newSessionID)
            host.trace("record_started", ["source": source, "session_id": newSessionID])
            host.trace("dictation_started", ["source": source, "session_id": newSessionID])
            if !host.isAppActive {
                await host.announceRecordingStarted()
                try requireCurrent(host, newSessionID, generation)
                host.trace("record_start_alert_requested", ["source": source, "session_id": newSessionID])
            }
            logger.info("record_started source=\(source, privacy: .public) session=\(newSessionID, privacy: .public)")
        } catch {
            guard isCurrent(host, newSessionID, generation) else {
                throw error
            }
            let nsError = error as NSError
            var fields = host.startFailureFields(error)
            fields.merge([
                "source": source,
                "error": String(describing: error),
                "error_domain": nsError.domain,
                "error_code": nsError.code,
            ]) { _, new in new }
            host.trace("record_start_failed", fields)
            host.sessionID = nil
            host.startedAt = nil
            host.setRecordingActive(false)
            host.clearOwner()
            host.releaseRecordingAudio()
            host.writeSnapshot { snap in
                snap.phase = .failed
                snap.sessionID = nil
                snap.startedAt = nil
                snap.errorCode = String(describing: error)
            }
            await host.endSurface(.startFailed(reason: host.startFailureReason(error)), sessionID: newSessionID)
            throw error
        }
    }

    private static func ensureSurface<H: DictationCaptureHost>(
        _ host: H, source: String, sessionID: String
    ) async throws {
        let isForegroundInAppStart = source == host.capturePolicy.foregroundStartSource && host.isAppActive
        do {
            try await host.startSurface(sessionID: sessionID)
        } catch {
            let failure = host.surfaceFailure(for: error)
            if failure.canDegrade, isForegroundInAppStart, host.isAppActive {
                host.trace("live_activity_degraded_foreground", [
                    "source": source,
                    "reason": String(describing: error),
                ])
                return
            }
            host.trace("live_activity_required_missing", ["source": source, "reason": failure.reason])
            throw failure.error
        }
    }

    // MARK: Stop

    @discardableResult
    public static func stop<H: DictationCaptureHost>(_ host: H, source: String) async throws -> String {
        guard host.finalizationTask == nil, !host.cancellationInProgress else { throw host.error(for: .busy) }
        let task = Task { @MainActor [weak host] () async throws -> String in
            guard let host else { throw CancellationError() }
            return try await performStop(host, source: source)
        }
        host.finalizationTask = task
        defer { host.finalizationTask = nil }
        return try await task.value
    }

    private static func performStop<H: DictationCaptureHost>(_ host: H, source: String) async throws -> String {
        guard let sessionID = host.sessionID, let capture = host.capture else {
            throw host.error(for: .notRecording)
        }
        var operationGeneration = host.recordingGeneration
        try requireCurrent(host, sessionID, operationGeneration)
        let endAssertion = host.beginStopAssertion()
        defer { endAssertion() }
        let policy = host.capturePolicy
        host.beginTimeline(sessionID, stage: "stop_accepted")
        host.trace("record_stop_requested", ["source": source, "session_id": sessionID])
        policy.logger.info("record_stop_requested source=\(source, privacy: .public) session=\(sessionID, privacy: .public)")
        host.writeSnapshot { snap in
            snap.phase = .stopping
        }
        host.stopMeterLoop()
        host.cancelLimitTask()
        let drained = host.drainCapture(capture, sessionID: sessionID, source: source)
        var samples = drained.samples
        host.mark("capture_stopped", sessionID: sessionID, fields: [
            "source": source, "audio_ms": samples.count / 16,
        ])
        host.trace("record_capture_audio_summary", drained.summary)
        host.detachCapture(capture)
        host.stopSpokenCommandDetection()
        host.releaseRecordingAudio()
        host.mark("audio_released", sessionID: sessionID, fields: [:])
        let spoken = host.pendingSpokenCommand
        var cutSource: String?
        if let spoken, spoken != .cancel,
           let cut = host.cutSpokenCommand(samples: samples, capture: capture, sessionID: sessionID) {
            samples = cut.samples
            cutSource = cut.source
        }
        host.clearPendingSpokenCommand()
        let scheduledGeneration = host.recordingGeneration
        var predecoded: H.Predecoded?
        var predecodedText = ""
        if samples.count >= policy.minimumSamples {
            do {
                let scheduled = try await host.finishScheduledDecode(samples: samples, generation: scheduledGeneration)
                try requireCurrent(host, sessionID, operationGeneration)
                if !scheduled.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    predecoded = scheduled.value
                    predecodedText = scheduled.text
                    host.mark("final_decode_done", sessionID: sessionID, fields: [:])
                    host.trace("scheduled_static15_finished", [
                        "session_id": sessionID,
                        "chars": scheduled.text.count,
                    ])
                }
            } catch {
                if !isCurrent(host, sessionID, operationGeneration) {
                    throw error
                }
                host.trace("scheduled_static15_finish_failed", [
                    "session_id": sessionID,
                    "error": error.localizedDescription,
                ])
            }
        } else {
            await host.cancelScheduledDecode(generation: scheduledGeneration)
            try requireCurrent(host, sessionID, operationGeneration)
        }
        host.recordingGeneration &+= 1
        operationGeneration = host.recordingGeneration
        host.incrementalDecodeTask?.cancel()
        await host.resetDecoderLanguage(generation: host.recordingGeneration)
        try requireCurrent(host, sessionID, operationGeneration)
        _ = await host.incrementalDecodeTask?.value
        try requireCurrent(host, sessionID, operationGeneration)
        host.incrementalDecodeTask = nil
        host.finishRealtimeTranscript(sessionID: sessionID, finalText: predecodedText)
        host.capturedSamples = samples
        host.setRecordingActive(false)
        host.clearOwner()
        host.mark("decoder_drained", sessionID: sessionID, fields: [:])

        guard samples.count >= policy.minimumSamples else {
            await host.finishLongForm(samples: samples, seal: true)
            try requireCurrent(host, sessionID, operationGeneration)
            if let spoken, let action = spoken.action {
                let copiedText = host.latestTranscript
                let copied = host.copyToClipboard(copiedText, sessionID: sessionID)
                await host.endSurface(.spokenCommandCopy(preview: copiedText, copied: copied), sessionID: sessionID)
                try requireCurrent(host, sessionID, operationGeneration)
                endSession(host)
                let outcome = DictationStopOutcome<H.EngineTag>.commandOnly(action: action, sessionID: sessionID)
                publish(host, outcome)
                host.didFinish(outcome.terminal)
                return host.latestTranscript
            }
            if !samples.isEmpty {
                host.trace("record_capture_no_speech", ["session_id": sessionID, "samples": samples.count])
                await host.endSurface(.noWords, sessionID: sessionID)
                try requireCurrent(host, sessionID, operationGeneration)
                endSession(host)
                let outcome = DictationStopOutcome<H.EngineTag>.empty(sessionID: sessionID, audioURL: nil)
                publish(host, outcome)
                host.didFinish(outcome.terminal)
                return ""
            }
            host.trace("record_capture_unreadable", ["session_id": sessionID, "samples": samples.count])
            await host.endSurface(.noAudio, sessionID: sessionID)
            try requireCurrent(host, sessionID, operationGeneration)
            endSession(host)
            let status = policy.noAudioStatus
            let outcome = DictationStopOutcome<H.EngineTag>.failed(status: status, sessionID: sessionID, audioURL: nil)
            publish(host, outcome)
            host.trace("dictation_failed", [
                "session_id": sessionID,
                "source": source,
                "error": "capture_unreadable",
            ])
            host.didFinish(outcome.terminal)
            throw host.error(for: .transcriptionFailed(status: status))
        }

        let retryURL = await host.saveRetryAudio(samples: samples, sessionID: sessionID)
        guard isCurrent(host, sessionID, operationGeneration) else {
            if let retryURL { try? FileManager.default.removeItem(at: retryURL) }
            throw CancellationError()
        }
        host.recordingURL = retryURL
        host.mark("retry_audio_saved", sessionID: sessionID, fields: [:])
        // Without the retry file the journal is the only copy, so it stays open.
        await host.finishLongForm(samples: samples, seal: retryURL != nil)
        try requireCurrent(host, sessionID, operationGeneration)

        await host.showProcessing()
        host.mark("processing_shown", sessionID: sessionID, fields: [:])
        try requireCurrent(host, sessionID, operationGeneration)
        host.writeSnapshot { snap in
            snap.phase = .transcribing
            snap.micLevel = nil
        }
        host.trace("dictation_transcribing", ["source": source, "session_id": sessionID])
        let forcedAction = spoken?.action
        let onsetCut = cutSource == "kws_onset"
        let transcribeGeneration = operationGeneration
        let finalSamples = samples
        let finalPredecoded = predecoded
        let ownership: @MainActor @Sendable () -> Bool = { [weak host] in
            guard let host else { return false }
            return isCurrent(host, sessionID, transcribeGeneration)
        }
        let work: @MainActor @Sendable () async -> DictationStopOutcome<H.EngineTag> = {
            await host.transcribe(
                samples: finalSamples, sessionID: sessionID, retryURL: retryURL,
                forcedAction: forcedAction, onsetCut: onsetCut,
                predecoded: finalPredecoded, ownership: ownership
            )
        }
        let outcome: DictationStopOutcome<H.EngineTag>
        let transcriptBefore = host.latestTranscriptID
        var savedBeforeExpiry = false
        switch await host.performContinued(work) {
        case .completed(let continued):
            try requireCurrent(host, sessionID, operationGeneration)
            outcome = continued
        case .unavailable:
            outcome = await work()
            try requireCurrent(host, sessionID, operationGeneration)
            host.trace("continued_processing_fallback_completed", [
                "session_id": sessionID,
                "outcome": traceName(outcome),
                "path": "bounded_background_task",
            ])
        case .aborted:
            // The system ended the work, not the person: the retry audio is the only copy.
            // A user cancel also lands here, having already moved the generation.
            try requireCurrent(host, sessionID, operationGeneration)
            host.trace("continued_processing_aborted", ["session_id": sessionID])
            // The finalizer removes the audio only when nothing is left to keep.
            if let retryURL, !FileManager.default.fileExists(atPath: retryURL.path) {
                savedBeforeExpiry = host.latestTranscriptID != transcriptBefore
                if savedBeforeExpiry {
                    let text = host.latestTranscript
                    let copied = host.copyToClipboard(text, sessionID: sessionID)
                    await host.endSurface(.spokenCommandCopy(preview: text, copied: copied), sessionID: sessionID)
                    outcome = .commandOnly(action: .copyTranscript, sessionID: sessionID)
                } else {
                    await host.endSurface(.cancelled(initialSilence: false), sessionID: sessionID)
                    outcome = .cancelled(sessionID: sessionID)
                }
            } else {
                await host.endSurface(.interrupted, sessionID: sessionID)
                outcome = .failed(status: "Transcription was interrupted.", sessionID: sessionID, audioURL: retryURL)
            }
            try requireCurrent(host, sessionID, operationGeneration)
        }
        if retryURL == nil {
            switch outcome {
            case .copied, .commandOnly, .cancelled:
                await host.finishLongForm(samples: finalSamples, seal: true)
                try requireCurrent(host, sessionID, operationGeneration)
            case .failed, .empty:
                break
            }
        }
        host.releaseRecordingAudio()

        host.sessionID = nil
        host.startedAt = nil
        host.recordingURL = nil
        publish(host, outcome)
        if savedBeforeExpiry { host.writeSnapshot { $0.resultID = host.latestTranscriptID } }
        host.trace("dictation_stopped", ["source": source, "session_id": sessionID])
        host.didFinish(outcome.terminal)
        switch outcome {
        case .copied, .commandOnly:
            return host.latestTranscript
        case let .failed(status, _, _):
            throw host.error(for: .transcriptionFailed(status: status))
        case .empty:
            return ""
        case .cancelled:
            throw host.error(for: .notRecording)
        }
    }

    private static func endSession<H: DictationCaptureHost>(_ host: H) {
        host.releaseRecordingAudio()
        host.sessionID = nil
        host.startedAt = nil
        host.recordingURL = nil
        host.capturedSamples = []
    }

    private static func traceName<Tag>(_ outcome: DictationStopOutcome<Tag>) -> String {
        switch outcome {
        case .copied: return "copied"
        case .commandOnly: return "command_only"
        case .failed: return "failed"
        case .empty: return "empty"
        case .cancelled: return "cancelled"
        }
    }

    /// Writes how the session ended for the processes waiting on it.
    public static func publish<H: DictationCaptureHost>(_ host: H, _ outcome: DictationStopOutcome<H.EngineTag>) {
        switch outcome {
        case .copied(_, let sessionID, _, _):
            host.writeSnapshot { snap in
                snap.phase = .ready
                snap.sessionID = sessionID
                snap.resultID = host.latestTranscriptID
                snap.errorCode = nil
            }
        case .commandOnly(_, let sessionID):
            host.writeSnapshot { snap in
                snap.phase = .ready
                snap.sessionID = sessionID
                snap.resultID = nil
                snap.errorCode = nil
            }
        case .failed(let status, let sessionID, _):
            host.writeSnapshot { snap in
                snap.phase = .failed
                snap.sessionID = sessionID
                snap.errorCode = status
            }
            host.trace("dictation_failed", ["error": status, "session_id": sessionID])
        case .empty(let sessionID, _):
            host.writeSnapshot { snap in
                snap.phase = .failed
                snap.sessionID = sessionID
                snap.resultID = nil
                snap.errorCode = "empty"
            }
            host.trace("dictation_failed", ["error": "empty", "session_id": sessionID])
        case .cancelled(let sessionID):
            host.writeSnapshot { snap in
                snap.phase = .cancelled
                snap.sessionID = sessionID
                snap.errorCode = nil
            }
        }
    }

    // MARK: Cancel

    public static func cancel<H: DictationCaptureHost>(_ host: H, source: String) async throws {
        guard host.sessionID != nil || host.startLifecycleTask != nil || host.finalizationTask != nil,
              !host.cancellationInProgress else { throw host.error(for: .notRecording) }
        host.cancellationInProgress = true
        defer { host.cancellationInProgress = false }
        let sessionID = host.sessionID ?? ""
        let cancelledGeneration = host.recordingGeneration
        host.recordingGeneration &+= 1
        host.startLifecycleTask?.cancel()
        host.cancelPendingCaptureStart()
        host.finalizationTask?.cancel()
        host.sessionID = nil
        host.trace("coordinator_cancel_requested", ["source": source])
        host.stopMeterLoop()
        host.cancelLimitTask()
        if let capture = host.capture {
            host.stopCapture(capture)
            host.detachCapture(capture)
        }
        host.stopSpokenCommandDetection()
        host.capture = nil
        host.clearPendingSpokenCommand()
        await host.cancelScheduledDecode(generation: cancelledGeneration)
        await host.resetDecoderLanguage(generation: host.recordingGeneration)
        host.incrementalDecodeTask?.cancel()
        _ = await host.incrementalDecodeTask?.value
        host.incrementalDecodeTask = nil
        host.cancelLongForm()
        // A cancel during a stop also discards a journal that was left open.
        if host.finalizationTask != nil { await host.finishLongForm(samples: [], seal: true) }
        host.cancelRealtimeTranscript(sessionID: sessionID)
        host.capturedSamples = []
        if let url = host.recordingURL { try? FileManager.default.removeItem(at: url) }
        host.setRecordingActive(false)
        host.clearOwner()
        host.deactivateAudioSession()
        host.writeSnapshot { snap in
            snap.phase = .cancelled
            snap.sessionID = sessionID
            snap.micLevel = nil
            snap.errorCode = nil
        }
        let initialSilence = source == "initial_silence"
        await host.endSurface(.cancelled(initialSilence: initialSilence), sessionID: sessionID)
        host.startedAt = nil
        host.recordingURL = nil
        host.trace("dictation_cancelled", [
            "source": source,
            "session_id": sessionID,
            "reason": initialSilence ? "initial_silence" : "user_cancelled",
        ])
        host.didFinish(.cancelled(sessionID: sessionID))
    }

    // MARK: Toggle, spoken commands, incremental decode

    public static func toggle<H: DictationCaptureHost>(_ host: H, source: String) async throws {
        switch host.controlState {
        case .busy:
            throw host.error(for: .busy)
        case .recording:
            guard host.isRecording else {
                try host.submitStopToOwner(source: source)
                return
            }
            _ = try await stop(host, source: source)
        case .idle:
            try await start(host, source: source)
        }
    }

    /// Ends the recording the way a spoken command asked. The host has stored the command.
    public static func finishForSpokenCommand<H: DictationCaptureHost>(
        _ host: H, _ kind: DictationSpokenCommandKind
    ) async {
        switch kind {
        case .cancel:
            try? await cancel(host, source: "kws")
        case .stop, .send:
            _ = try? await stop(host, source: "kws")
        }
    }

    /// Runs at most one incremental decode at a time, over a snapshot of the audio so far.
    public static func scheduleIncrementalDecode<H: DictationCaptureHost>(
        _ host: H,
        sessionID: String,
        generation: UInt64,
        samples: () -> [Float],
        decode: @escaping @MainActor ([Float]) async -> Void
    ) {
        guard host.incrementalDecodeTask == nil, host.sessionID == sessionID else { return }
        let snapshot = samples()
        guard !snapshot.isEmpty else { return }
        host.incrementalDecodeTask = Task { @MainActor [weak host] in
            await decode(snapshot)
            guard let host,
                  host.recordingGeneration == generation,
                  host.sessionID == sessionID else { return }
            host.incrementalDecodeTask = nil
        }
    }

    // MARK: Guards

    private static func isCurrent<H: DictationCaptureHost>(_ host: H, _ sessionID: String, _ generation: UInt64) -> Bool {
        !Task.isCancelled && host.sessionID == sessionID && host.recordingGeneration == generation
    }

    private static func requireCurrent<H: DictationCaptureHost>(
        _ host: H, _ sessionID: String, _ generation: UInt64
    ) throws {
        guard isCurrent(host, sessionID, generation) else { throw CancellationError() }
    }

    private static func elapsedMs(since start: DispatchTime) -> Int {
        Int((DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000)
    }
}
