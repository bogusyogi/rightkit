import Foundation

/// A transcribed watch recording ready to be saved.
public struct WatchPreparedTranscript<Engine> {
    public let text: String
    public let polishedText: String
    public let engine: Engine
    public let engineName: String
    public let decodeMS: Int

    public init(text: String, polishedText: String, engine: Engine, engineName: String, decodeMS: Int) {
        self.text = text
        self.polishedText = polishedText
        self.engine = engine
        self.engineName = engineName
        self.decodeMS = decodeMS
    }
}

/// The host's wording for what the watch is told about a recording.
public struct WatchTranscriptionMessages: Sendable {
    public var processed: String
    public var noSpeech: String
    public var missingAudio: String
    public var failed: String
    public init(processed: String, noSpeech: String, missingAudio: String, failed: String) {
        self.processed = processed
        self.noSpeech = noSpeech
        self.missingAudio = missingAudio
        self.failed = failed
    }
}

/// What one transcription outcome means for the watch, the inbox status and the trace.
public struct WatchTranscriptionNotice {
    public let recordingID: String
    public let succeeded: Bool
    public let message: String
    public let preview: String?
    /// Kept as the inbox's last error when not nil.
    public let lastError: String?
    public let event: String
    public let fields: [String: Any]

    /// Nil when nothing should be reported (the recording is only waiting for a speech model).
    public init?<Engine>(_ outcome: WatchTranscriptionOutcome<WatchPreparedTranscript<Engine>>,
                         messages: WatchTranscriptionMessages) {
        switch outcome {
        case let .processed(id, prepared, waited, totalMS):
            let polishedText = prepared?.polishedText ?? ""
            recordingID = id
            succeeded = true
            message = messages.processed
            preview = polishedText
            lastError = nil
            event = "watch_transcription_ready"
            fields = [
                "session_id": "watch-\(id)",
                "chars": polishedText.count,
                "engine": prepared?.engineName ?? "unknown",
                "decode_ms": prepared?.decodeMS ?? 0,
                "model_wait_ms": waited,
                "total_ms": totalMS,
            ]
        case let .noSpeech(id):
            recordingID = id
            succeeded = false
            message = messages.noSpeech
            preview = nil
            lastError = messages.noSpeech
            event = "watch_transcription_no_speech"
            fields = ["session_id": "watch-\(id)"]
        case let .terminal(id, reason):
            let text = reason == "missing_audio" ? messages.missingAudio : messages.failed
            recordingID = id
            succeeded = false
            message = text
            preview = nil
            lastError = text
            event = "watch_transcription_terminal"
            fields = ["session_id": "watch-\(id)", "reason": text]
        case let .deferred(id, error, waitingForModel):
            guard !waitingForModel else { return nil }
            recordingID = id
            succeeded = false
            message = messages.failed
            preview = nil
            lastError = nil
            event = "watch_transcription_failed"
            fields = ["session_id": "watch-\(id)", "error": error]
        }
    }
}

public extension WatchTranscriptionSession {
    /// Runs one decode attempt for `record`. Model-required and no-speech errors pass through
    /// without counting model wait; an empty transcript throws `emptyTranscript`.
    func decode<Decoded>(
        _ record: WatchReceivedRecording,
        transcribe: @MainActor () async throws -> Decoded,
        text: @MainActor (Decoded) -> String,
        isModelRequired: @MainActor (Error) -> Bool,
        isNoSpeech: @MainActor (Error) -> Bool,
        takeModelWait: @MainActor () async -> Int,
        emptyTranscript: Error
    ) async throws -> (result: Decoded, text: String, decodeMS: Int) {
        let result: Decoded
        do {
            result = try await transcribe()
        } catch {
            if isModelRequired(error) { throw modelRequiredFailure }
            if isNoSpeech(error) { throw error }
            addModelWait(await takeModelWait(), for: record.id)
            throw error
        }
        addModelWait(await takeModelWait(), for: record.id)
        let elapsed = decodeMS(for: record.id)
        let trimmed = text(result).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw emptyTranscript }
        return (result, trimmed, elapsed)
    }
}
