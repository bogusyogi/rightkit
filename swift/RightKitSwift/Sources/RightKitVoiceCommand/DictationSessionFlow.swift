import Foundation

public enum DictationStartFailure: Equatable, Sendable {
    case storageUnavailable
    case modelRequired
    case permissionUndetermined
    case other
}

public enum DictationStopFailure: Equatable, Sendable {
    case notRecording
    case empty
    case other
}

/// An app's recording error that says how the session screen treats it.
public protocol DictationSessionErrorClassifying: Error {
    var startFailure: DictationStartFailure { get }
    var stopFailure: DictationStopFailure { get }
}

/// The host's wording for every status and notice the flow sets.
public struct DictationSessionCopy: Sendable {
    public var recording: String
    public var storageUnavailable: String
    public var modelRequiredStatus: String
    public var modelRequiredNotice: String
    public var permissionRequired: String
    public var permissionDenied: String
    public var startFailed: @Sendable (String) -> String
    public var transcribing: String
    public var noActiveRecordingToStop: String
    public var noTranscriptCaptured: String
    public var stopFailed: String
    public var transcriptReady: String
    public var promptSendSuffix: String
    public var opening: @Sendable (IOSOpenTarget) -> String
    public var runningShortcut: @Sendable (String) -> String
    public var recordingCancelled: String
    public var transcriptionFailedStatus: @Sendable (String) -> String
    public var transcriptionFailedNotice: @Sendable (String) -> String
    public var emptyRetryable: String
    public var recovered: String
    public var nothingToRetry: String
    public var retrying: String
    public var noActiveRecordingToCancel: String

    public init(
        recording: String, storageUnavailable: String, modelRequiredStatus: String,
        modelRequiredNotice: String, permissionRequired: String, permissionDenied: String,
        startFailed: @escaping @Sendable (String) -> String, transcribing: String,
        noActiveRecordingToStop: String, noTranscriptCaptured: String, stopFailed: String,
        transcriptReady: String, promptSendSuffix: String,
        opening: @escaping @Sendable (IOSOpenTarget) -> String,
        runningShortcut: @escaping @Sendable (String) -> String, recordingCancelled: String,
        transcriptionFailedStatus: @escaping @Sendable (String) -> String,
        transcriptionFailedNotice: @escaping @Sendable (String) -> String,
        emptyRetryable: String, recovered: String, nothingToRetry: String, retrying: String,
        noActiveRecordingToCancel: String
    ) {
        self.recording = recording
        self.storageUnavailable = storageUnavailable
        self.modelRequiredStatus = modelRequiredStatus
        self.modelRequiredNotice = modelRequiredNotice
        self.permissionRequired = permissionRequired
        self.permissionDenied = permissionDenied
        self.startFailed = startFailed
        self.transcribing = transcribing
        self.noActiveRecordingToStop = noActiveRecordingToStop
        self.noTranscriptCaptured = noTranscriptCaptured
        self.stopFailed = stopFailed
        self.transcriptReady = transcriptReady
        self.promptSendSuffix = promptSendSuffix
        self.opening = opening
        self.runningShortcut = runningShortcut
        self.recordingCancelled = recordingCancelled
        self.transcriptionFailedStatus = transcriptionFailedStatus
        self.transcriptionFailedNotice = transcriptionFailedNotice
        self.emptyRetryable = emptyRetryable
        self.recovered = recovered
        self.nothingToRetry = nothingToRetry
        self.retrying = retrying
        self.noActiveRecordingToCancel = noActiveRecordingToCancel
    }
}

/// The screen-facing recording state and the effects the flow drives.
@MainActor
public protocol DictationSessionHost: AnyObject {
    associatedtype EngineTag: Equatable & Sendable

    var isRecording: Bool { get set }
    var isTranscribing: Bool { get set }
    var isMicTesting: Bool { get }
    var status: String { get set }
    var latestAudioURL: URL? { get set }
    var recordingStartedAt: CFAbsoluteTime? { get set }
    var currentSessionID: String? { get set }
    var modelRequiredForDictation: Bool { get set }
    var latestSavedTranscript: String { get }
    var latestSavedTranscriptID: UUID? { get }

    func startCapture() async throws
    func stopCapture(source: String) async throws
    func cancelCapture() async throws
    func startFailure(for error: Error) -> DictationStartFailure
    func stopFailure(for error: Error) -> DictationStopFailure
    /// The user-facing reason a capture could not start.
    func startFailureReason(for error: Error) -> String
    func requestMicrophonePermission() async -> Bool
    func startMeterPolling()
    func stopMeterPolling()
    func showWarning(_ message: String, seconds: Double)
    func recordStartedFeedback()
    func recordStoppedFeedback()
    func recordCancelledFeedback()
    func markStopTapped()
    func containsTranscript(id: UUID) -> Bool
    func insertTranscript(id: UUID, text: String, engine: EngineTag)
    func reloadTranscripts() async
    func transcriptBecameVisible(sessionID: String)
    func transcriptHandled(sessionID: String, characters: Int)
    func openTarget(_ target: IOSOpenTarget)
    func runShortcut(named name: String)
    func copyLatestTranscript()
    func sessionDidEnd() async
    /// Restores an interrupted recording's audio from its journal, if there is one.
    func recoverJournaledAudio() async -> URL?
    func showRetryProcessing() async
    func transcribeRetry(_ url: URL, sessionID: String) async -> DictationStopOutcome<EngineTag>
}

public extension DictationSessionHost {
    func startFailure(for error: Error) -> DictationStartFailure {
        (error as? any DictationSessionErrorClassifying)?.startFailure ?? .other
    }

    func stopFailure(for error: Error) -> DictationStopFailure {
        (error as? any DictationSessionErrorClassifying)?.stopFailure ?? .other
    }
}

@MainActor
public enum DictationSessionFlow {
    public static func toggle<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async {
        guard !host.isTranscribing else { return }
        if host.isRecording {
            await stop(host, source: "manual", copy: copy)
        } else {
            await start(host, copy: copy)
        }
    }

    private static func beginCapture<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async throws {
        host.isRecording = true
        host.status = copy.recording
        host.recordStartedFeedback()
        try await host.startCapture()
    }

    private static func resetStart<H: DictationSessionHost>(_ host: H) {
        host.isRecording = false
        host.recordingStartedAt = nil
        host.stopMeterPolling()
    }

    private static func reportStartFailure<H: DictationSessionHost>(
        _ host: H, error: Error, copy: DictationSessionCopy
    ) {
        let reason = host.startFailureReason(for: error)
        host.status = copy.startFailed(reason)
        host.showWarning(copy.startFailed(reason), seconds: 4)
    }

    public static func start<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async {
        do {
            try await beginCapture(host, copy: copy)
        } catch {
            let failure = host.startFailure(for: error)
            resetStart(host)
            switch failure {
            case .storageUnavailable:
                host.status = copy.storageUnavailable
                host.showWarning(host.status, seconds: 6)
            case .modelRequired:
                host.modelRequiredForDictation = true
                host.status = copy.modelRequiredStatus
                host.showWarning(copy.modelRequiredNotice, seconds: 6)
            case .permissionUndetermined:
                guard await host.requestMicrophonePermission() else {
                    host.status = copy.permissionRequired
                    host.showWarning(copy.permissionDenied, seconds: 6)
                    return
                }
                do {
                    try await beginCapture(host, copy: copy)
                } catch {
                    resetStart(host)
                    reportStartFailure(host, error: error, copy: copy)
                }
            case .other:
                reportStartFailure(host, error: error, copy: copy)
            }
        }
    }

    public static func stop<H: DictationSessionHost>(_ host: H, source: String, copy: DictationSessionCopy) async {
        host.markStopTapped()
        host.isRecording = false
        host.recordingStartedAt = nil
        host.isTranscribing = true
        host.status = copy.transcribing
        host.stopMeterPolling()
        host.recordStoppedFeedback()
        do {
            try await host.stopCapture(source: source)
        } catch {
            guard host.isTranscribing else { return }
            host.isTranscribing = false
            switch host.stopFailure(for: error) {
            case .notRecording:
                host.status = copy.noActiveRecordingToStop
            case .empty:
                host.status = copy.noTranscriptCaptured
            case .other:
                host.status = copy.stopFailed
                host.showWarning(host.status, seconds: 6)
            }
        }
    }

    public static func cancel<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async {
        do {
            try await host.cancelCapture()
            host.recordCancelledFeedback()
        } catch {
            host.status = copy.noActiveRecordingToCancel
        }
    }

    public static func captureStarted<H: DictationSessionHost>(
        _ host: H, sessionID: String, copy: DictationSessionCopy
    ) {
        host.isRecording = true
        host.recordingStartedAt = CFAbsoluteTimeGetCurrent()
        host.currentSessionID = sessionID
        host.status = copy.recording
        host.startMeterPolling()
    }

    private static func existing(_ url: URL?) -> URL? {
        guard let url, FileManager.default.fileExists(atPath: url.path) else { return nil }
        return url
    }

    private static func showSavedTranscript<H: DictationSessionHost>(_ host: H, engine: H.EngineTag) {
        guard let id = host.latestSavedTranscriptID, !host.containsTranscript(id: id) else { return }
        let text = host.latestSavedTranscript
        guard !text.isEmpty else { return }
        host.insertTranscript(id: id, text: text, engine: engine)
    }

    private static func scheduleDeferredReload<H: DictationSessionHost>(_ host: H) {
        Task { @MainActor [weak host] in
            try? await Task.sleep(nanoseconds: 400_000_000)
            await host?.reloadTranscripts()
        }
    }

    public static func finished<H: DictationSessionHost>(
        _ host: H, outcome: DictationTerminalOutcome<H.EngineTag>, copy: DictationSessionCopy
    ) async {
        host.isRecording = false
        host.recordingStartedAt = nil
        host.stopMeterPolling()
        switch outcome {
        case .transcript(_, let sessionID, let engine, let action):
            host.isTranscribing = false
            host.latestAudioURL = nil
            showSavedTranscript(host, engine: engine)
            host.transcriptBecameVisible(sessionID: sessionID)
            scheduleDeferredReload(host)
            let characters = host.latestSavedTranscript.count
            var newStatus = copy.transcriptReady
            if action == .copyTranscriptAndPromptSend {
                newStatus += copy.promptSendSuffix
            } else if case let .openApp(target) = action {
                host.openTarget(target)
                newStatus += " " + copy.opening(target)
            } else if case let .runShortcut(name) = action {
                host.runShortcut(named: name)
                newStatus += " " + copy.runningShortcut(name)
            }
            host.status = newStatus
            host.transcriptHandled(sessionID: sessionID, characters: characters)
        case .commandOnly(let action, _):
            host.isTranscribing = false
            host.latestAudioURL = nil
            switch action {
            case .openApp(let target):
                host.openTarget(target)
                host.status = copy.opening(target)
            case .runShortcut(let name):
                host.runShortcut(named: name)
            case .copyTranscript, .copyTranscriptAndPromptSend:
                host.copyLatestTranscript()
                if action == .copyTranscriptAndPromptSend, !host.latestSavedTranscript.isEmpty {
                    host.status += copy.promptSendSuffix
                }
            case .cancelTranscript:
                host.status = copy.recordingCancelled
            }
        case .failed(let failure):
            host.isTranscribing = false
            host.latestAudioURL = existing(failure.audioURL)
            host.status = copy.transcriptionFailedStatus(failure.status)
            host.showWarning(copy.transcriptionFailedNotice(failure.status), seconds: 6)
        case .empty(_, let audioURL):
            host.isTranscribing = false
            host.latestAudioURL = existing(audioURL)
            host.status = host.latestAudioURL == nil ? copy.noTranscriptCaptured : copy.emptyRetryable
        case .cancelled:
            host.isTranscribing = false
            host.latestAudioURL = nil
            host.status = copy.recordingCancelled
        }
        await host.sessionDidEnd()
    }

    public static func recoverInterrupted<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async {
        guard !host.isRecording, !host.isTranscribing, host.latestAudioURL == nil else { return }
        let recovered = await host.recoverJournaledAudio()
        guard let recovered, !host.isRecording, !host.isTranscribing, host.latestAudioURL == nil else { return }
        host.latestAudioURL = recovered
        host.status = copy.recovered
    }

    /// At launch the history loads first; then audio left by a dead recording is restored.
    public static func restoreAtLaunch<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) {
        Task { @MainActor [weak host] in
            await host?.reloadTranscripts()
            guard let host else { return }
            await recoverInterrupted(host, copy: copy)
        }
    }

    public static func retry<H: DictationSessionHost>(_ host: H, copy: DictationSessionCopy) async {
        guard !host.isRecording, !host.isMicTesting, !host.isTranscribing else { return }
        guard let audioURL = existing(host.latestAudioURL) else {
            host.latestAudioURL = nil
            host.status = copy.nothingToRetry
            return
        }
        host.isTranscribing = true
        host.status = copy.retrying
        await host.showRetryProcessing()
        let outcome = await host.transcribeRetry(audioURL, sessionID: "retry-" + UUID().uuidString)
        host.isTranscribing = false
        await finished(host, outcome: outcome.terminal, copy: copy)
    }
}
