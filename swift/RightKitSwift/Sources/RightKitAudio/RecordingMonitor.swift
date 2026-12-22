import Foundation
import os

public enum RecordingSilenceDecision: Equatable, Sendable {
    case keepRecording
    case discardInitialSilence
    case stopAfterPostSpeechSilence
}

public struct RecordingMonitorPolicy: Sendable {
    public var meterInterval: TimeInterval = 0.08
    public var forceFlushInterval: TimeInterval = 0.5
    public var maxDuration: TimeInterval
    public var limitWarningLead: TimeInterval = 30
    public var initialSilenceDiscard: TimeInterval = 30
    public var postSpeechSilenceStop: TimeInterval = 60
    public var captureStallTimeout: TimeInterval = 6
    public var ownerLeaseRefreshInterval: TimeInterval = 5

    public init(maxDuration: TimeInterval) { self.maxDuration = maxDuration }

    public func silenceDecision(elapsedMs: Int, heardSpeech: Bool, lastSpeechAt: DispatchTime?,
                                now: DispatchTime = .now()) -> RecordingSilenceDecision {
        let elapsed = Double(max(elapsedMs, 0)) / 1_000
        guard heardSpeech else {
            return elapsed >= initialSilenceDiscard ? .discardInitialSilence : .keepRecording
        }
        guard let lastSpeechAt else { return .keepRecording }
        let silence = now.uptimeNanoseconds >= lastSpeechAt.uptimeNanoseconds
            ? Double(now.uptimeNanoseconds - lastSpeechAt.uptimeNanoseconds) / 1_000_000_000
            : 0
        return silence >= postSpeechSilenceStop ? .stopAfterPostSpeechSilence : .keepRecording
    }
}

/// One reading of the active capture.
public struct RecordingMeterReading: Sendable {
    public var sampleCount: Int
    public var level: Double
    public var elapsedMs: Int
    public var heardSpeech: Bool
    public var lastSpeechAt: DispatchTime?

    public init(sampleCount: Int, level: Double, elapsedMs: Int, heardSpeech: Bool, lastSpeechAt: DispatchTime?) {
        self.sampleCount = sampleCount
        self.level = level
        self.elapsedMs = elapsedMs
        self.heardSpeech = heardSpeech
        self.lastSpeechAt = lastSpeechAt
    }
}

/// What the monitor needs from the recording owner.
@MainActor
public protocol RecordingMonitorHost: AnyObject {
    var isRecording: Bool { get }
    var recordingSessionID: String? { get }
    var recordingStartedAt: Date? { get }
    /// Nil when there is no capture.
    var meterReading: RecordingMeterReading? { get }
    func renewOwnerLease() throws
    func publishMicLevel(_ level: Double)
    /// Returns false when the level could not be persisted.
    func persistMicLevel(_ level: Double) -> Bool
    func warnRecordingLimit()
    /// Keep the audio, cancelling only if stopping fails.
    func finishRecording(source: String) async
    func stopRecording(source: String) async throws
    func cancelRecording(source: String) async throws
}

/// Meter, owner-lease, stall, silence and duration-limit control of a running recording.
@MainActor
public final class RecordingMonitor {
    public weak var host: (any RecordingMonitorHost)?
    public let policy: RecordingMonitorPolicy
    public var automaticSilenceActionPending = false
    private var meterTask: Task<Void, Never>?
    private var limitTask: Task<Void, Never>?
    private var lastForcedFlushAt: Date = .distantPast
    private var lastMicBucket = -1
    private var lastOwnerLeaseWriteAt: Date = .distantPast
    private var captureStall: CaptureStallDetector
    private let record: @MainActor (String, [String: Any]) -> Void
    private let logger: Logger
    private let sleep: @Sendable (TimeInterval) async -> Void

    public init(policy: RecordingMonitorPolicy, logger: Logger,
                record: @escaping @MainActor (String, [String: Any]) -> Void,
                sleep: @escaping @Sendable (TimeInterval) async -> Void = { seconds in
                    try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                }) {
        self.policy = policy
        self.logger = logger
        self.record = record
        self.sleep = sleep
        captureStall = CaptureStallDetector(timeout: policy.captureStallTimeout)
    }

    deinit {
        limitTask?.cancel()
        meterTask?.cancel()
    }

    public func startMeterLoop() {
        stopMeterLoop()
        lastMicBucket = -1
        lastForcedFlushAt = .distantPast
        captureStall.reset()
        let interval = policy.meterInterval
        let sleep = self.sleep
        meterTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                self.tick()
                await sleep(interval)
            }
        }
    }

    public func stopMeterLoop() {
        meterTask?.cancel()
        meterTask = nil
    }

    public func tick(now: Date = Date()) {
        guard let host, let reading = host.meterReading else { return }
        if now.timeIntervalSince(lastOwnerLeaseWriteAt) >= policy.ownerLeaseRefreshInterval {
            lastOwnerLeaseWriteAt = now
            do {
                try host.renewOwnerLease()
            } catch {
                record("record_owner_lease_lost", [
                    "error": String(describing: error),
                    "session_id": host.recordingSessionID ?? "",
                ])
                let record = self.record
                Task { @MainActor [weak host] in
                    guard let host, host.isRecording else { return }
                    do {
                        try await host.cancelRecording(source: "owner_lease_lost")
                    } catch {
                        record("record_owner_lease_cancel_failed", [
                            "error": String(describing: error),
                            "session_id": host.recordingSessionID ?? "",
                        ])
                    }
                }
                return
            }
        }
        if let stalled = captureStall.observe(sampleCount: reading.sampleCount, now: now) {
            record("record_capture_stalled", [
                "session_id": host.recordingSessionID ?? "",
                "samples": reading.sampleCount,
                "stalled_ms": Int(stalled * 1_000),
            ])
            Task { @MainActor in
                await host.finishRecording(source: "capture_stalled")
            }
        }
        guard host.isRecording, !automaticSilenceActionPending else { return }
        switch policy.silenceDecision(elapsedMs: reading.elapsedMs, heardSpeech: reading.heardSpeech,
                                      lastSpeechAt: reading.lastSpeechAt) {
        case .keepRecording:
            break
        case .discardInitialSilence:
            automaticSilenceActionPending = true
            record("record_initial_silence_discarded", [
                "session_id": host.recordingSessionID ?? "",
                "threshold_ms": Int(policy.initialSilenceDiscard * 1_000),
            ])
            Task { @MainActor in
                try? await host.cancelRecording(source: "initial_silence")
            }
            return
        case .stopAfterPostSpeechSilence:
            automaticSilenceActionPending = true
            record("record_post_speech_silence_stop", [
                "session_id": host.recordingSessionID ?? "",
                "threshold_ms": Int(policy.postSpeechSilenceStop * 1_000),
            ])
            Task { @MainActor in
                do {
                    try await host.stopRecording(source: "post_speech_silence")
                } catch {
                    try? await host.cancelRecording(source: "post_speech_silence")
                }
            }
            return
        }
        if host.isRecording, let startedAt = host.recordingStartedAt,
           now.timeIntervalSince(startedAt) >= policy.maxDuration {
            record("record_duration_limit", [
                "session_id": host.recordingSessionID ?? "",
                "elapsed_ms": Int(now.timeIntervalSince(startedAt) * 1_000),
                "limit_ms": Int(policy.maxDuration) * 1_000,
                "via": "meter_tick_backstop",
            ])
            logger.info("record_duration_limit")
            Task { @MainActor in
                guard host.isRecording else { return }
                do {
                    try await host.stopRecording(source: "duration_limit")
                } catch {
                    try? await host.cancelRecording(source: "duration_limit")
                }
            }
            return
        }
        let raw = min(max(reading.level, 0), 1)
        let bucket = Int((raw / 0.02).rounded())
        let shouldForce = now.timeIntervalSince(lastForcedFlushAt) >= policy.forceFlushInterval
        if bucket == lastMicBucket && !shouldForce { return }
        lastMicBucket = bucket
        host.publishMicLevel(raw)
        if shouldForce {
            lastForcedFlushAt = now
            if !host.persistMicLevel(raw) {
                record("record_meter_snapshot_write_failed", [
                    "session_id": host.recordingSessionID ?? "",
                ])
            }
        }
    }

    public func scheduleRecordingLimit() {
        cancelLimitTask()
        let warningDelay = max(0, policy.maxDuration - policy.limitWarningLead)
        let lead = policy.limitWarningLead
        let sleep = self.sleep
        limitTask = Task { [weak self] in
            await sleep(warningDelay)
            guard !Task.isCancelled else { return }
            self?.warnLimit()
            await sleep(lead)
            guard !Task.isCancelled else { return }
            self?.enforceLimit()
        }
    }

    public func cancelLimitTask() {
        limitTask?.cancel()
        limitTask = nil
    }

    private func warnLimit() {
        guard let host, host.isRecording else { return }
        host.warnRecordingLimit()
        record("record_duration_warning", [
            "session_id": host.recordingSessionID ?? "",
            "lead_ms": Int(policy.limitWarningLead * 1_000),
        ])
    }

    private func enforceLimit() {
        guard let host, host.isRecording else { return }
        let elapsed = host.recordingStartedAt.map { Date().timeIntervalSince($0) } ?? 0
        record("record_duration_limit", [
            "session_id": host.recordingSessionID ?? "",
            "elapsed_ms": Int(elapsed * 1_000),
            "limit_ms": Int(policy.maxDuration) * 1_000,
        ])
        logger.info("record_duration_limit")
        Task { @MainActor in
            do {
                try await host.stopRecording(source: "duration_limit")
            } catch {
                try? await host.cancelRecording(source: "duration_limit")
            }
        }
    }
}
