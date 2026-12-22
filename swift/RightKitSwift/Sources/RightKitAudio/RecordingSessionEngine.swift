#if os(iOS)
@preconcurrency import AVFoundation
import Foundation
import os

/// Which activation failures are worth retrying or need the session activated again.
public struct RecordingSessionErrorPolicy: Sendable {
    public var isRetryable: @Sendable (NSError) -> Bool
    public var activationFailureCodes: Set<Int>
    public var cannotInterruptOthersCode: Int

    public init(isRetryable: @escaping @Sendable (NSError) -> Bool,
                activationFailureCodes: Set<Int>, cannotInterruptOthersCode: Int) {
        self.isRetryable = isRetryable
        self.activationFailureCodes = activationFailureCodes
        self.cannotInterruptOthersCode = cannotInterruptOthersCode
    }
}

private final class NotificationTokens: @unchecked Sendable {
    var observers: [NSObjectProtocol] = []
    deinit {
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
    }
}

/// Audio-session setup, route recovery, lifecycle notifications & release for dictation capture.
@MainActor
public final class RecordingSessionEngine {
    public weak var host: (any RecordingSessionHost)?
    public private(set) var lifecycleState = "unknown"
    public private(set) var lifecycleEvent = "none"
    private var lifecycleAt: DispatchTime?
    private var lifecycleSource = "unknown"
    private var resumptionRecommendation = "unknown"
    private var startAt: DispatchTime?
    private var startSource = "unknown"
    private var attempt = 0
    private var generation: UInt64 = 0
    private var captureConfiguration: RecordingAudioPolicy.CaptureConfiguration = .foreground
    public private(set) var lastStartAttemptIndex = 0
    public private(set) var captureLifecycleTask: Task<WarmAudioCapture, Error>? {
        didSet {
            let task = captureLifecycleTask
            pendingStart.withLock { $0 = task }
        }
    }
    private let pendingStart = OSAllocatedUnfairLock<Task<WarmAudioCapture, Error>?>(initialState: nil)

    private let record: @MainActor (String, [String: Any]) -> Void
    private let recordLaunch: @MainActor (String, [String: Any]) -> Void
    private let logger: Logger
    private let errorPolicy: RecordingSessionErrorPolicy
    private let isAppActive: @MainActor () -> Bool
    private let didDeactivate: @MainActor () -> Void
    private let makeCapture: () -> WarmAudioCapture
    private let tokens = NotificationTokens()
    /// The one capture instance, kept warm between recordings.
    public private(set) lazy var warmCapture: WarmAudioCapture = makeCapture()

    public init(logger: Logger, errorPolicy: RecordingSessionErrorPolicy,
                record: @escaping @MainActor (String, [String: Any]) -> Void,
                recordLaunch: @escaping @MainActor (String, [String: Any]) -> Void,
                isAppActive: @escaping @MainActor () -> Bool,
                makeCapture: @escaping () -> WarmAudioCapture,
                didDeactivate: @escaping @MainActor () -> Void = {}) {
        self.logger = logger
        self.errorPolicy = errorPolicy
        self.record = record
        self.recordLaunch = recordLaunch
        self.isAppActive = isAppActive
        self.makeCapture = makeCapture
        self.didDeactivate = didDeactivate
    }

    private func trace(_ event: String, fields: [String: Any] = [:]) { record(event, fields) }
    private func traceLaunch(_ event: String, fields: [String: Any] = [:]) { recordLaunch(event, fields) }

    private func traceSetupPhase(_ stage: String, since start: DispatchTime, source: String) {
        trace("record_setup_phase", fields: [
            "stage": stage,
            "elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000),
            "source": source,
        ])
    }

    public func lifecycleFields(
        source: String? = nil,
        attempt attemptNumber: Int? = nil,
        outcome: String? = nil
    ) -> [String: Any] {
        let session = AVAudioSession.sharedInstance()
        var fields: [String: Any] = [
            "lifecycle_state": lifecycleState,
            "lifecycle_event": lifecycleEvent,
            "lifecycle_source": lifecycleSource,
            "resumption_recommendation": resumptionRecommendation,
            "selected_input_port_type": session.currentRoute.inputs.first?.portType.rawValue ?? "none",
            "selected_output_port_type": session.currentRoute.outputs.first?.portType.rawValue ?? "none",
            "audio_category": session.category.rawValue,
            "audio_mode": session.mode.rawValue,
            "audio_options": RecordingAudioPolicy.optionNames(session.categoryOptions).joined(separator: ","),
        ]
        fields["source"] = source ?? startSource
        fields["capture_start_source"] = startSource
        fields["attempt"] = attemptNumber ?? self.attempt
        if let start = startAt {
            fields["elapsed_ms"] = Int(
                (DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000
            )
        } else {
            fields["elapsed_ms"] = 0
        }
        if let outcome { fields["outcome"] = outcome }
        return fields
    }

    public func recordLifecycle(
        event: String,
        state: String,
        source: String,
        outcome: String? = nil,
        context: [String: Any] = [:]
    ) {
        lifecycleState = state
        lifecycleEvent = event
        lifecycleSource = source
        lifecycleAt = DispatchTime.now()
        var fields = lifecycleFields(source: source)
        fields["lifecycle_event"] = event
        fields["lifecycle_state"] = state
        fields["lifecycle_source"] = source
        if let outcome { fields["outcome"] = outcome }
        for (key, value) in context { fields[key] = value }
        trace("record_audio_session_lifecycle", fields: fields)
    }

    /// Cancels a capture start in flight. Callable from the owner's deinit.
    public nonisolated func cancelPendingStart() {
        pendingStart.withLock { $0 }?.cancel()
    }

    public func startCapture(
        source: String,
        beforeCapture: (@MainActor () async throws -> Void)? = nil
    ) async throws -> WarmAudioCapture {
        if let inFlight = captureLifecycleTask {
            return try await inFlight.value
        }
        captureConfiguration = RecordingAudioPolicy.captureConfiguration(appActive: isAppActive())
        traceLaunch("record_capture_task_queued", fields: ["source": source])
        let recordLaunch = self.recordLaunch
        let task = Task<WarmAudioCapture, Error> { [weak self] in
            recordLaunch("record_capture_task_entered", ["source": source])
            guard let self else { throw WarmAudioCapture.CaptureError.unsupportedFormat }
            return try await self.performCaptureStartWithRouteRecovery(source: source, beforeCapture: beforeCapture)
        }
        captureLifecycleTask = task
        defer { captureLifecycleTask = nil }
        return try await task.value
    }

    public static func probeCaptureHealth(_ capture: WarmAudioCapture) async -> WarmAudioCapture.RawHealth {
        await awaitRawHealth(capture, timeout: RecordingAudioPolicy.firstCaptureCallbackTimeout) {
            $0.callbackCount > 0
        }
        guard capture.rawHealth.callbackCount > 0 else { return capture.rawHealth }
        await awaitRawHealth(capture, timeout: RecordingAudioPolicy.probeFrameAccumulationTimeout) {
            $0.frameCount >= RecordingAudioPolicy.minimumProbeFrameCount
        }
        return capture.rawHealth
    }

    private static func awaitRawHealth(
        _ capture: WarmAudioCapture,
        timeout: Duration,
        until isSatisfied: (WarmAudioCapture.RawHealth) -> Bool
    ) async {
        let (wakes, continuation) = AsyncStream<Void>.makeStream()
        capture.bufferHandler = { _ in continuation.yield() }
        let deadline = Task {
            try? await Task.sleep(for: timeout)
            continuation.finish()
        }
        defer {
            deadline.cancel()
            capture.bufferHandler = nil
            continuation.finish()
        }
        if isSatisfied(capture.rawHealth) { return }
        for await _ in wakes {
            if isSatisfied(capture.rawHealth) { return }
        }
    }

    public static var environmentFields: [String: Any] {
        var model = utsname()
        uname(&model)
        let machine = withUnsafePointer(to: &model.machine) {
            $0.withMemoryRebound(to: CChar.self, capacity: Int(_SYS_NAMELEN)) { String(cString: $0) }
        }
        return [
            "os_version": {
                let v = ProcessInfo.processInfo.operatingSystemVersion
                return "\(v.majorVersion).\(v.minorVersion).\(v.patchVersion)"
            }(),
            "device_model": machine,
        ]
    }

    private static func sessionStateFields(_ session: AVAudioSession) -> [String: Any] {
        var fields: [String: Any] = environmentFields
        fields.merge([
            "audio_category": session.category.rawValue,
            "audio_mode": session.mode.rawValue,
            "audio_options": RecordingAudioPolicy.optionNames(session.categoryOptions)
                .joined(separator: ","),
            "route_inputs": session.currentRoute.inputs.map(\.portType.rawValue)
                .joined(separator: ","),
            "route_outputs": session.currentRoute.outputs.map(\.portType.rawValue)
                .joined(separator: ","),
            "available_inputs": (session.availableInputs ?? []).map(\.portType.rawValue)
                .joined(separator: ","),
            "preferred_input": session.preferredInput?.portType.rawValue ?? "none",
            "other_audio_playing": session.isOtherAudioPlaying,
            "secondary_audio_silenced_hint": session.secondaryAudioShouldBeSilencedHint,
            "session_sample_rate": session.sampleRate,
            "session_input_channels": session.inputNumberOfChannels,
        ]) { _, new in new }
        if #available(iOS 26.0, *) {
            fields["hq_enabled"] = session.currentRoute.inputs.first?
                .bluetoothMicrophoneExtension?.highQualityRecording.isEnabled ?? "unknown"
        }
        return fields
    }

    private func removeMixingBeforeEngine(source: String) {
        let session = AVAudioSession.sharedInstance()
        var options = session.categoryOptions
        options.subtract([.mixWithOthers, .duckOthers, .interruptSpokenAudioAndMixWithOthers])
        var fields = Self.sessionStateFields(session)
        fields["source"] = source
        fields["requested_options"] = RecordingAudioPolicy.optionNames(options)
        trace("record_nonmix_switch_before", fields: fields)
        let started = Date()
        RecordingAudioPolicy.selfInterruptSuppressedUntil = Date().addingTimeInterval(1.5)
        var failure: NSError?
        do {
            try session.setCategory(.playAndRecord, mode: session.mode, options: options)
        } catch {
            failure = error as NSError
            RecordingAudioPolicy.selfInterruptSuppressedUntil = nil
        }
        fields = Self.sessionStateFields(session)
        fields["source"] = source
        fields["elapsed_ms"] = Int(Date().timeIntervalSince(started) * 1_000)
        fields["request_succeeded"] = failure == nil
        if let failure {
            fields["error_domain"] = failure.domain
            fields["error_code"] = failure.code
        }
        trace("record_nonmix_switch_result", fields: fields)
    }

    private func applySessionPreference(_ name: String, source: String, _ apply: () throws -> Void) {
        do {
            try apply()
        } catch {
            trace("record_session_preference_failed", fields: [
                "source": source,
                "preference": name,
                "error_domain": (error as NSError).domain,
                "error_code": (error as NSError).code,
            ])
        }
    }

    private static func msSinceRouteReady(_ instant: DispatchTime) -> Int {
        guard let readyAt = RecordingAudioPolicy.lastRouteReadyAt,
              instant.uptimeNanoseconds >= readyAt.uptimeNanoseconds else { return -1 }
        return Int((instant.uptimeNanoseconds - readyAt.uptimeNanoseconds) / 1_000_000)
    }

    private func performCaptureStartWithRouteRecovery(
        source: String,
        beforeCapture: (@MainActor () async throws -> Void)?
    ) async throws -> WarmAudioCapture {
        let recoveryGeneration = generation
        startAt = DispatchTime.now()
        startSource = source
        attempt = 0
        lifecycleState = "starting"
        lifecycleEvent = "capture_start_requested"
        lifecycleSource = source

        let offsetsMs = RecordingAudioPolicy.retryOffsetsMs(inAppButton: source == "in_app_button")
        let sequenceStart = DispatchTime.now()
        RecordingAudioPolicy.lastRouteReadyAt = nil
        var lastError: Error?
        var sessionWasActivated = false
        for (index, offsetMs) in offsetsMs.enumerated() {
            guard generation == recoveryGeneration else {
                throw WarmAudioCapture.CaptureError.lifecycleInvalidated
            }
            attempt = index + 1
            if offsetMs > 0 {
                if !sessionWasActivated {
                    await deactivateAndWait(source: "retry_attempt_\(index + 1)")
                }
                let deadline = sequenceStart.uptimeNanoseconds + offsetMs * 1_000_000
                let now = DispatchTime.now().uptimeNanoseconds
                if deadline > now {
                    try? await Task.sleep(nanoseconds: deadline - now)
                }
            }
            do {
                if !sessionWasActivated {
                    try await startSession(source: source)
                    sessionWasActivated = true
                }
                try await beforeCapture?()
                guard generation == recoveryGeneration else {
                    throw WarmAudioCapture.CaptureError.lifecycleInvalidated
                }
                let capture = warmCapture
                capture.engineConfigurationChangeHandler = { [weak self] generation in
                    Task { @MainActor [weak self] in
                        await self?.handleEngineConfigurationChange(generation: generation)
                    }
                }
                let engineSetupAt = DispatchTime.now()
                try capture.start(voiceProcessingEnabled: false)
                guard generation == recoveryGeneration else {
                    capture.stop()
                    throw WarmAudioCapture.CaptureError.lifecycleInvalidated
                }
                let engineStartedAt = DispatchTime.now()
                traceSetupPhase("engine_setup", since: engineSetupAt, source: source)
                let liveSession = AVAudioSession.sharedInstance()
                trace("record_post_engine_audio_policy", fields: [
                    "audio_mode": liveSession.mode.rawValue,
                    "audio_options": RecordingAudioPolicy.optionNames(liveSession.categoryOptions).joined(separator: ","),
                    "duck_others_active": liveSession.categoryOptions.contains(.duckOthers),
                    "other_audio_playing": liveSession.isOtherAudioPlaying,
                    "output_volume": Double(liveSession.outputVolume),
                    "route_inputs": liveSession.currentRoute.inputs.map { $0.portType.rawValue }.joined(separator: ","),
                    "route_outputs": liveSession.currentRoute.outputs.map { $0.portType.rawValue }.joined(separator: ","),
                ])
                trace("engine_start_returned_success", fields: [
                    "source": source,
                    "attempt": index + 1,
                ])
                let health = await Self.probeCaptureHealth(capture)
                guard generation == recoveryGeneration else {
                    capture.stop()
                    throw WarmAudioCapture.CaptureError.lifecycleInvalidated
                }
                var healthFields = health.telemetryFields
                healthFields["source"] = source
                healthFields["attempt"] = index + 1
                healthFields["capture_health_passed"] = !health.verdict.isDead
                if health.verdict.isDead {
                    healthFields["capture_health_failure_reason"] = health.verdict.rawValue
                    trace("record_capture_health_failed", fields: healthFields)
                    capture.stop()
                    throw WarmAudioCapture.CaptureError.capturePathDead(health)
                }
                trace("record_capture_health", fields: healthFields)
                trace("record_capture_engine_started", fields: [
                    "source": source,
                    "attempt": index + 1,
                    "app_active": isAppActive(),
                    "sequence_elapsed_ms": Int(
                        (engineStartedAt.uptimeNanoseconds - sequenceStart.uptimeNanoseconds) / 1_000_000
                    ),
                    "ready_elapsed_ms": Int(
                        (DispatchTime.now().uptimeNanoseconds - sequenceStart.uptimeNanoseconds) / 1_000_000
                    ),
                    "hardware_input_rate": capture.boundInputSampleRate,
                    "hardware_channels": Int(capture.boundInputChannelCount),
                    "conversion_target_rate": capture.conversionTargetSampleRate,
                    "session_sample_rate": AVAudioSession.sharedInstance().sampleRate,
                    "route_ready_to_engine_start_ms": Self.msSinceRouteReady(engineStartedAt),
                    "other_audio_playing": AVAudioSession.sharedInstance().isOtherAudioPlaying,
                    "capture_health": health.verdict.rawValue,
                    "raw_max_abs": Double(health.maxAbs),
                ])
                lastStartAttemptIndex = index + 1
                return capture
            } catch {
                lastError = error
                let isFinalAttempt = !(isRetryableCaptureStartError(error) && index < offsetsMs.count - 1)
                if isSessionActivationError(error) { sessionWasActivated = false }
                trace("record_capture_start_retry", fields: [
                    "attempt": index + 1,
                    "app_active": isAppActive(),
                    "final_attempt": isFinalAttempt,
                    "offset_ms": Int(offsetMs),
                    "attempts_planned": offsetsMs.count,
                    "sequence_elapsed_ms": Int(
                        (DispatchTime.now().uptimeNanoseconds - sequenceStart.uptimeNanoseconds) / 1_000_000
                    ),
                    "route_ready_to_engine_start_ms": Self.msSinceRouteReady(DispatchTime.now()),
                    "other_audio_playing": AVAudioSession.sharedInstance().isOtherAudioPlaying,
                    "actual_input_port_type": AVAudioSession.sharedInstance()
                        .currentRoute.inputs.first?.portType.rawValue ?? "none",
                    "retryable": isRetryableCaptureStartError(error),
                    "error": String(describing: error)
                ])
                guard isRetryableCaptureStartError(error), index < offsetsMs.count - 1 else {
                    throw error
                }
            }
        }
        throw lastError ?? WarmAudioCapture.CaptureError.unsupportedFormat
    }

    private func isRetryableCaptureStartError(_ error: Error) -> Bool {
        if case WarmAudioCapture.CaptureError.alreadyRunning = error { return false }
        if case WarmAudioCapture.CaptureError.lifecycleInvalidated = error { return false }
        if case WarmAudioCapture.CaptureError.capturePathDead = error { return false }
        if error is WarmAudioCapture.CaptureError { return true }
        if error is RecordingAudioPolicy.PolicyError { return true }
        return errorPolicy.isRetryable(error as NSError)
    }

    private func isSessionActivationError(_ error: Error) -> Bool {
        if error is WarmAudioCapture.CaptureError { return false }
        if error is RecordingAudioPolicy.PolicyError { return true }
        let nsError = error as NSError
        return errorPolicy.activationFailureCodes.contains(nsError.code)
    }

    private func startSession(source: String) async throws {
        let session = AVAudioSession.sharedInstance()
        let appActive = !captureConfiguration.startedInBackground
        let mode = AVAudioSession.Mode.default
        let selectPhoneMic = !appActive
        let bluetoothMediaOutputPresent = session.currentRoute.outputs.contains {
            $0.portType == .bluetoothA2DP || $0.portType == .bluetoothLE
        }
        let usePhoneMicForMedia = selectPhoneMic && session.isOtherAudioPlaying && bluetoothMediaOutputPresent
        var baseOptions = RecordingAudioPolicy.baseOptions(appActive: appActive)
        if usePhoneMicForMedia {
            baseOptions.remove(.allowBluetoothHFP)
            baseOptions.insert(.allowBluetoothA2DP)
        }

        let categorySetupAt = DispatchTime.now()
        try session.setCategory(.playAndRecord, mode: mode, options: baseOptions)
        traceSetupPhase("category", since: categorySetupAt, source: source)

        let availableInputs = session.availableInputs ?? []
        let bluetoothInputs = availableInputs.filter {
            $0.portType == .bluetoothHFP || $0.portType == .bluetoothLE
        }
        let bluetoothInputPortTypes = bluetoothInputs.map(\.portType.rawValue)
        let bluetoothInputPresent = !bluetoothInputs.isEmpty
        var hqSupported: Bool?
        if #available(iOS 26.0, *), bluetoothInputPresent {
            hqSupported = bluetoothInputs.contains {
                $0.bluetoothMicrophoneExtension?.highQualityRecording.isSupported == true
            }
        }

        let systemPreferencesAt = DispatchTime.now()
        if !appActive {
            applySessionPreference("prefers_no_system_alert_interruptions", source: source) {
                try session.setPrefersNoInterruptionsFromSystemAlerts(true)
            }
            applySessionPreference("allow_haptics_and_system_sounds", source: source) {
                try session.setAllowHapticsAndSystemSoundsDuringRecording(true)
            }
        }
        traceSetupPhase("system_preferences", since: systemPreferencesAt, source: source)

        let formatPreferencesAt = DispatchTime.now()
        let preferredRateBefore = session.preferredSampleRate
        applySessionPreference("preferred_sample_rate", source: source) {
            try session.setPreferredSampleRate(16_000)
        }
        applySessionPreference("preferred_input_channels", source: source) {
            try session.setPreferredInputNumberOfChannels(1)
        }
        traceSetupPhase("format_preferences", since: formatPreferencesAt, source: source)

        var plan = RecordingAudioPolicy.Plan(
            mode: mode,
            baseOptions: baseOptions,
            options: RecordingAudioPolicy.optionNames(baseOptions),
            bluetoothInputPresent: bluetoothInputPresent,
            bluetoothInputPortTypes: bluetoothInputPortTypes,
            hqSupported: hqSupported,
            preferredInputSet: false,
            appActive: appActive
        )

        var plannedFields = RecordingAudioPolicy.telemetryFields(for: plan, outcome: nil)
        plannedFields["source"] = source
        plannedFields["other_audio_playing"] = session.isOtherAudioPlaying
        plannedFields["secondary_audio_silenced_hint"] = session.secondaryAudioShouldBeSilencedHint
        plannedFields["preferred_sample_rate_before"] = preferredRateBefore
        plannedFields["preferred_sample_rate_after"] = session.preferredSampleRate
        for (key, value) in lifecycleFields(source: source, attempt: attempt, outcome: "planned") {
            plannedFields[key] = value
        }
        trace("record_audio_policy_planned", fields: plannedFields)
        RecordingAudioPolicy.lastAttempt = plan
        RecordingAudioPolicy.lastOutcome = nil

        try await activateSession(session, plan: plan, source: source)
        let activatedAt = DispatchTime.now()

        if selectPhoneMic {
            guard let phoneMic = session.availableInputs?.first(where: { $0.portType == .builtInMic }) else {
                throw RecordingAudioPolicy.PolicyError.phoneMicrophoneNotSelected
            }
            try session.setPreferredInput(phoneMic)
            plan.preferredInputSet = true
            RecordingAudioPolicy.lastAttempt = plan
            for _ in 0..<10 {
                if session.currentRoute.inputs.first?.portType == .builtInMic { break }
                try await Task.sleep(nanoseconds: 40_000_000)
            }
            let selected = session.currentRoute.inputs.first?.portType == .builtInMic
            trace("record_media_phone_mic_fallback", fields: [
                "source": source,
                "selected": selected,
                "requested_output": usePhoneMicForMedia ? "BluetoothA2DPOutput" : "Receiver",
                "actual_input_port_type": session.currentRoute.inputs.first?.portType.rawValue ?? "none",
                "other_audio_playing": session.isOtherAudioPlaying,
            ])
            guard selected else { throw RecordingAudioPolicy.PolicyError.phoneMicrophoneNotSelected }
        }
        let routeSettledAt = DispatchTime.now()
        let activationToRouteMs = Int(
            (routeSettledAt.uptimeNanoseconds - activatedAt.uptimeNanoseconds) / 1_000_000
        )
        RecordingAudioPolicy.lastRouteReadyAt = routeSettledAt

        let currentRoute = session.currentRoute
        let routeInputs = currentRoute.inputs.map(\.portType.rawValue)
        let routeOutputs = currentRoute.outputs.map(\.portType.rawValue)
        var hqEnabled: Bool?
        if #available(iOS 26.0, *) {
            hqEnabled = currentRoute.inputs.first?.bluetoothMicrophoneExtension?.highQualityRecording.isEnabled
        }
        let mixWithOthersActive = session.categoryOptions.contains(.mixWithOthers)
        let duckOthersActive = session.categoryOptions.contains(.duckOthers)
        let transport = RecordingAudioPolicy.classifyTransport(
            portType: currentRoute.inputs.first?.portType,
            hqEnabled: hqEnabled
        )
        let outcome = RecordingAudioPolicy.Outcome(
            activated: true,
            routeInputs: routeInputs,
            routeOutputs: routeOutputs,
            hqEnabled: hqEnabled,
            bluetoothTransport: transport,
            mixWithOthersActive: mixWithOthersActive,
            duckOthersActive: duckOthersActive,
            errorDomain: nil,
            errorCode: nil
        )
        RecordingAudioPolicy.lastOutcome = outcome
        var activatedFields = RecordingAudioPolicy.telemetryFields(for: plan, outcome: outcome)
        activatedFields["source"] = source
        for (key, value) in Self.environmentFields { activatedFields[key] = value }
        activatedFields["actual_input_port_type"] = currentRoute.inputs.first?.portType.rawValue ?? "none"
        activatedFields["actual_output_port_type"] = currentRoute.outputs.first?.portType.rawValue ?? "none"
        activatedFields["background_mix_enabled"] = !appActive && mixWithOthersActive
        activatedFields["session_sample_rate"] = session.sampleRate
        activatedFields["session_input_channels"] = session.inputNumberOfChannels
        activatedFields["activation_to_route_ms"] = activationToRouteMs
        activatedFields["other_audio_playing"] = session.isOtherAudioPlaying
        activatedFields["secondary_audio_silenced_hint"] = session.secondaryAudioShouldBeSilencedHint
        trace("record_session_activated", fields: activatedFields)

        if !appActive {
            removeMixingBeforeEngine(source: source)
        }
    }

    private func activateSession(
        _ session: AVAudioSession,
        plan: RecordingAudioPolicy.Plan,
        source: String
    ) async throws {
        let activationAt = DispatchTime.now()
        defer { traceSetupPhase("activation", since: activationAt, source: source) }
        do {
            var usedAsyncActivation = false
            #if compiler(>=6.4)
            if #available(iOS 27.0, *), plan.appActive {
                usedAsyncActivation = true
                let activated = try await session.activate(options: [])
                if activated {
                    recordLifecycle(
                        event: "activation_completed",
                        state: "active",
                        source: source,
                        outcome: "activated"
                    )
                }
                trace("record_session_activation_api", fields: [
                    "source": source,
                    "api": "async_ios27",
                    "activated": activated,
                    "attempt": attempt,
                    "elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - activationAt.uptimeNanoseconds) / 1_000_000),
                ])
                if !activated {
                    throw RecordingAudioPolicy.PolicyError.sessionNotActivated
                }
            }
            #endif
            if !usedAsyncActivation {
                try session.setActive(true)
                recordLifecycle(
                    event: "activation_completed",
                    state: "active",
                    source: source,
                    outcome: "activated"
                )
                trace("record_session_activation_api", fields: [
                    "source": source,
                    "api": "set_active_legacy",
                    "attempt": attempt,
                    "elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - activationAt.uptimeNanoseconds) / 1_000_000),
                ])
            }
        } catch {
            let nsError = error as NSError
            let outcome = RecordingAudioPolicy.Outcome(
                activated: false,
                routeInputs: session.currentRoute.inputs.map(\.portType.rawValue),
                routeOutputs: session.currentRoute.outputs.map(\.portType.rawValue),
                hqEnabled: nil,
                bluetoothTransport: .none,
                mixWithOthersActive: session.categoryOptions.contains(.mixWithOthers),
                duckOthersActive: session.categoryOptions.contains(.duckOthers),
                errorDomain: nsError.domain,
                errorCode: nsError.code
            )
            RecordingAudioPolicy.lastOutcome = outcome
            var fields = RecordingAudioPolicy.telemetryFields(for: plan, outcome: outcome)
            fields["source"] = source
            for (key, value) in lifecycleFields(source: source, attempt: attempt, outcome: "activation_failed") {
                fields[key] = value
            }
            fields["other_audio_playing"] = session.isOtherAudioPlaying
            fields["secondary_audio_silenced_hint"] = session.secondaryAudioShouldBeSilencedHint
            if nsError.code == errorPolicy.cannotInterruptOthersCode {
                fields["policy_stale_suspected"] = true
                fields["actual_category"] = session.category.rawValue
                fields["actual_mode"] = session.mode.rawValue
                fields["actual_options"] = RecordingAudioPolicy
                    .optionNames(session.categoryOptions)
                    .joined(separator: ",")
                fields["expected_mix_with_others"] = !plan.appActive
            }
            trace("record_session_activation_failed", fields: fields)
            throw error
        }
    }

    public func deactivate(source: String = "stop_or_cancel") {
        Task { @MainActor [weak self] in
            await self?.deactivateAndWait(source: source)
        }
    }

    public func deactivateAndWait(source: String) async {
        let session = AVAudioSession.sharedInstance()
        let startedAt = DispatchTime.now()
        do {
            var usedAsyncDeactivation = false
            #if compiler(>=6.4)
            if #available(iOS 27.0, *) {
                usedAsyncDeactivation = true
                let deactivated = try await session.deactivate(options: [.notifyOthersOnDeactivation])
                recordLifecycle(
                    event: "deactivation_completed",
                    state: deactivated ? "inactive" : "deactivation_pending",
                    source: source,
                    outcome: deactivated ? "deactivated" : "not_deactivated",
                    context: [
                        "api": "async_ios27",
                        "deactivated": deactivated,
                        "deactivation_elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - startedAt.uptimeNanoseconds) / 1_000_000),
                    ]
                )
                trace("record_audio_session_deactivated", fields: lifecycleFields(
                    source: source,
                    attempt: attempt,
                    outcome: deactivated ? "deactivated" : "not_deactivated"
                ))
            }
            #endif
            if !usedAsyncDeactivation {
                try session.setActive(false, options: .notifyOthersOnDeactivation)
                recordLifecycle(
                    event: "deactivation_completed",
                    state: "inactive",
                    source: source,
                    outcome: "deactivated",
                    context: [
                        "api": "set_active_legacy",
                        "deactivation_elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - startedAt.uptimeNanoseconds) / 1_000_000),
                    ]
                )
                trace("record_audio_session_deactivated", fields: lifecycleFields(
                    source: source,
                    attempt: attempt,
                    outcome: "deactivated"
                ))
            }
        } catch {
            let nsError = error as NSError
            let api: String
            if #available(iOS 27.0, *) {
                api = "async_ios27"
            } else {
                api = "set_active_legacy"
            }
            recordLifecycle(
                event: "deactivation_failed",
                state: "unknown",
                source: source,
                outcome: "failed",
                context: [
                    "api": api,
                    "error_domain": nsError.domain,
                    "error_code": nsError.code,
                    "deactivation_elapsed_ms": Int((DispatchTime.now().uptimeNanoseconds - startedAt.uptimeNanoseconds) / 1_000_000),
                ]
            )
            trace("record_audio_session_deactivation_failed", fields: lifecycleFields(
                source: source,
                attempt: attempt,
                outcome: "failed"
            ).merging([
                "error_domain": nsError.domain,
                "error_code": nsError.code,
            ]) { current, _ in current })
        }
        didDeactivate()
        applySessionPreference("prefers_no_system_alert_interruptions", source: source) {
            try session.setPrefersNoInterruptionsFromSystemAlerts(false)
        }
    }

    public func installObservers() {
        let center = NotificationCenter.default
        guard tokens.observers.isEmpty else { return }
        var observers: [NSObjectProtocol] = [
            center.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: nil) { [weak self] notification in
                let reason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
                Task { @MainActor [weak self] in await self?.handleRouteChange(reason: reason) }
            },
            center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: nil) { [weak self] _ in
                Task { @MainActor [weak self] in await self?.handleMediaServicesWereReset() }
            },
        ]
        var modern = false
        #if compiler(>=6.4)
        if #available(iOS 27.0, *) {
            modern = true
            observers.append(center.addObserver(forName: AVAudioSession.didBecomeActiveNotification, object: nil, queue: nil) { [weak self] _ in
                Task { @MainActor [weak self] in
                    self?.recordLifecycle(event: "did_become_active", state: "active", source: "notification", outcome: "observed")
                }
            })
            observers.append(center.addObserver(forName: AVAudioSession.didBecomeInactiveNotification, object: nil, queue: nil) { [weak self] notification in
                let present = notification.userInfo?[AVAudioSession.deactivationContextKey] != nil
                let context = notification.userInfo?[AVAudioSession.deactivationContextKey]
                    as? AVAudioSession.DeactivationContext
                let sourceCode: (any Sendable)? = context?.source.rawValue
                let hasInterruption = context.map { $0.interruptionContext != nil }
                let system = context?.source == .system
                Task { @MainActor [weak self] in
                    await self?.handleDidBecomeInactive(
                        contextPresent: present, sourceCode: sourceCode,
                        interruptionContextPresent: hasInterruption, wasSystemDeactivation: system)
                }
            })
            observers.append(center.addObserver(forName: AVAudioSession.resumptionRecommendationNotification, object: nil, queue: nil) { [weak self] notification in
                var recommendation = "unknown"
                if let context = notification.userInfo?[AVAudioSession.resumptionContextKey] as? AVAudioSession.ResumptionContext {
                    recommendation = context.recommendation.rawValue == 1 ? "should_resume" : "should_not_resume"
                }
                let value = recommendation
                Task { @MainActor [weak self] in self?.handleResumptionRecommendation(value) }
            })
        }
        #endif
        if !modern {
            observers.append(center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: nil) { [weak self] notification in
                let type = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                Task { @MainActor [weak self] in await self?.handleInterruption(type: type) }
            })
        }
        tokens.observers = observers
    }

    private func handleMediaServicesWereReset() async {
        generation &+= 1
        let generation = self.generation
        captureLifecycleTask?.cancel()
        recordLifecycle(
            event: "media_services_reset",
            state: "reset",
            source: "notification",
            outcome: "invalidated",
            context: ["generation": generation]
        )
        let recording = host?.isRecording == true
        trace("record_media_services_reset", fields: [
            "generation": generation,
            "recording": recording,
            "session_id": host?.recordingSessionID ?? "none",
        ])
        warmCapture.engineConfigurationChangeHandler = nil
        await RecordingSessionResponse.mediaServicesReset(host, stopIdleCapture: { warmCapture.stop() })
    }

    private func handleEngineConfigurationChange(generation: UInt64) async {
        guard let host, host.isRecording, let capture = host.activeCapture,
              capture.engineGeneration != generation else { return }
        trace("record_engine_configuration_recovery", fields: [
            "generation": generation,
            "current_generation": capture.engineGeneration,
            "session_id": host.recordingSessionID ?? "none",
        ])
        do {
            try capture.recoverAfterConfigurationChange(
                expectedGeneration: capture.engineGeneration,
                voiceProcessingEnabled: false,
                inputOnlyIO: false
            )
            trace("record_engine_configuration_recovered", fields: [
                "generation": capture.engineGeneration,
                "session_id": host.recordingSessionID ?? "none",
                "hardware_input_rate": capture.boundInputSampleRate,
                "hardware_channels": Int(capture.boundInputChannelCount),
            ])
        } catch {
            trace("record_engine_configuration_recovery_failed", fields: [
                "generation": generation,
                "error_domain": (error as NSError).domain,
                "error_code": (error as NSError).code,
            ])
            await host.finishRecording(source: "engine_configuration_changed")
        }
    }

    private func handleDidBecomeInactive(
        contextPresent: Bool,
        sourceCode: (any Sendable)?,
        interruptionContextPresent: Bool?,
        wasSystemDeactivation: Bool
    ) async {
        var contextFields: [String: Any] = ["deactivation_context_present": contextPresent]
        if let sourceCode { contextFields["deactivation_source_code"] = sourceCode }
        if let interruptionContextPresent { contextFields["interruption_context_present"] = interruptionContextPresent }
        recordLifecycle(
            event: "did_become_inactive",
            state: "inactive",
            source: "notification",
            outcome: "observed",
            context: contextFields
        )
        await RecordingSessionResponse.sessionBecameInactive(host, wasSystemDeactivation: wasSystemDeactivation)
    }

    private func handleResumptionRecommendation(_ recommendation: String) {
        resumptionRecommendation = recommendation
        recordLifecycle(
            event: "resumption_recommendation",
            state: lifecycleState,
            source: "notification",
            outcome: recommendation,
            context: ["recommendation": recommendation]
        )
    }

    private func handleInterruption(type: UInt?) async {
        await RecordingSessionResponse.interruption(
            host,
            typeRaw: type,
            suppressedUntil: RecordingAudioPolicy.selfInterruptSuppressedUntil,
            consumeSuppression: { RecordingAudioPolicy.selfInterruptSuppressedUntil = nil },
            trace: { [weak self] event, fields in
                if event == "record_interrupted_by_session" { self?.logger.warning("record_interrupted_by_session") }
                self?.trace(event, fields: fields)
            }
        )
    }

    private func handleRouteChange(reason: UInt?) async {
        await RecordingSessionResponse.routeChange(host, reasonRaw: reason, trace: { [weak self] event, fields in
            self?.logger.warning("record_route_changed")
            self?.trace(event, fields: fields)
        })
    }
}
#endif
