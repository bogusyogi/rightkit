import Foundation

extension WatchRecordingReceiptEvent {
    /// The telemetry line for this event, its name starting with `prefix`.
    public func trace(prefix: String) -> (name: String, fields: [String: Any]) {
        func name(_ kind: WatchRecordingReceiptKind, _ suffix: String) -> String {
            switch kind {
            case .acknowledgement: return "\(prefix)_ack_\(suffix)"
            case .rollback: return "\(prefix)_rollback_\(suffix)"
            }
        }
        switch self {
        case let .queued(kind, recordingID, immediateAttempted):
            return (name(kind, "queued"), ["recording_id": recordingID, "immediate": immediateAttempted])
        case let .immediateFailed(kind, recordingID, error):
            return (name(kind, "immediate_failed"), ["recording_id": recordingID, "error": error])
        }
    }
}

extension WatchRecordingStorageError {
    /// What the watch is told when its recording is refused.
    public static func rollbackReason(for error: any Error, tooLong: String) -> String {
        if let storageError = error as? WatchRecordingStorageError, case .invalidDuration = storageError {
            return tooLong
        }
        return error.localizedDescription
    }
}

extension WatchReceivedRecording {
    /// The session a transcript of this recording is saved under.
    public var transcriptSessionID: String { "watch-\(id)" }
    public var transcriptDate: Date { startedAt ?? receivedAt }
}

extension WatchTranscriptionSession {
    /// Decodes, picks the mode sent with the recording (else `fallbackMode`), polishes and returns
    /// what is to be saved.
    public func prepare<Decoded, Engine, Mode: RawRepresentable>(
        _ record: WatchReceivedRecording,
        metadata: [String: Any],
        modeKey: String,
        transcribe: @MainActor () async throws -> Decoded,
        text: @MainActor (Decoded) -> String,
        isModelRequired: @MainActor (Error) -> Bool,
        takeModelWait: @MainActor () async -> Int,
        emptyTranscript: Error,
        fallbackMode: @MainActor () -> Mode,
        polish: @MainActor (String, Mode) async -> String,
        engine: @MainActor (Decoded) -> (engine: Engine, name: String)
    ) async throws -> Prepared where Prepared == WatchPreparedTranscript<Engine>, Mode.RawValue == String {
        let decoded = try await decode(
            record,
            transcribe: transcribe,
            text: text,
            isModelRequired: isModelRequired,
            isNoSpeech: { self.isNoSpeech($0) },
            takeModelWait: takeModelWait,
            emptyTranscript: emptyTranscript
        )
        let mode: Mode
        if let sent = (metadata[modeKey] as? String).flatMap(Mode.init(rawValue:)) {
            mode = sent
        } else {
            mode = fallbackMode()
        }
        let polished = await polish(decoded.text, mode)
        let used = engine(decoded.result)
        return WatchPreparedTranscript(
            text: decoded.text,
            polishedText: polished,
            engine: used.engine,
            engineName: used.name,
            decodeMS: decoded.decodeMS
        )
    }
}

/// What a record widget shows.
public struct WatchRecordWidgetState: Equatable, Sendable {
    public static let refreshInterval: TimeInterval = 60

    public let isRecording: Bool
    public let startedAt: Date?
    public let pendingCount: Int

    public init(_ snapshot: WatchRecordingStateSnapshot?) {
        isRecording = snapshot?.isRecording ?? false
        startedAt = snapshot?.startedAt
        pendingCount = snapshot?.pendingCount ?? 0
    }

    public var relevance: WatchRecordRelevance? {
        WatchRecordRelevance.forState(isRecording: isRecording, pendingCount: pendingCount)
    }

    public static func label(
        isRecording: Bool, pendingCount: Int,
        recording: String, waiting: (Int) -> String, idle: String
    ) -> String {
        if isRecording { return recording }
        if pendingCount > 0 { return waiting(pendingCount) }
        return idle
    }
}

/// The one thing a recorder's status line shows, most urgent first.
public enum WatchRecorderFooterContent: Equatable, Sendable {
    case error(String)
    case recovery(String)
    case result(WatchProcessingResult)
    case transfer
    case recording
    case idle

    public static func resolve(
        error: String?,
        recovery: @autoclosure () -> String?,
        result: WatchProcessingResult?,
        pendingCount: Int,
        transferStatus: WatchTransferStatus,
        isRecording: Bool
    ) -> WatchRecorderFooterContent {
        if let error { return .error(error) }
        if let recovery = recovery() { return .recovery(recovery) }
        if let result { return .result(result) }
        if pendingCount > 0 { return .transfer }
        if case .failed = transferStatus { return .transfer }
        return isRecording ? .recording : .idle
    }
}
