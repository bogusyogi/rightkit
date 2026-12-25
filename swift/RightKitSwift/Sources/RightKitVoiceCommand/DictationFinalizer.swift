import Foundation

public struct DictationDecode<EngineTag: Equatable & Sendable>: Sendable {
    public var text: String
    public var engine: EngineTag
    public var engineName: String
    public var engineTagName: String

    public init(text: String, engine: EngineTag, engineName: String, engineTagName: String) {
        self.text = text
        self.engine = engine
        self.engineName = engineName
        self.engineTagName = engineTagName
    }
}

public struct DictationDecodeTelemetry {
    public var waitMS: Int
    public var fields: [String: Any]

    public init(waitMS: Int = 0, fields: [String: Any] = [:]) {
        self.waitMS = waitMS
        self.fields = fields
    }
}

/// What the host's system surface should show when a session ends.
public enum DictationSurfaceEnding: Equatable, Sendable {
    case noWords
    case discarded
    case commandReady
    case noTranscriptToCopy(preview: String)
    case copied(preview: String)
    case ready(preview: String)
    case failed
}

public struct DictationFinalizeServices<EngineTag: Equatable & Sendable> {
    public var takeDecodeTelemetry: @MainActor () async -> DictationDecodeTelemetry
    public var trimOnsetResidue: @MainActor (String) -> String?
    public var endSurface: @MainActor (DictationSurfaceEnding) async -> Void
    public var latestTranscript: @MainActor () -> String
    public var copy: @MainActor (String) -> Bool
    public var polish: @MainActor (String) async -> (text: String, suffix: String)
    /// Returns false when the transcript was not stored; the captured audio is then kept.
    public var save: @MainActor (_ raw: String, _ polished: String, _ engine: EngineTag) -> Bool
    public var didSave: @MainActor () -> Void
    public var mark: @MainActor (_ stage: String, _ fields: [String: Any]) -> Void
    public var trace: @MainActor (String, [String: Any]) -> Void
    public var saveFailedMessage: String

    public init(
        takeDecodeTelemetry: @escaping @MainActor () async -> DictationDecodeTelemetry,
        trimOnsetResidue: @escaping @MainActor (String) -> String?,
        endSurface: @escaping @MainActor (DictationSurfaceEnding) async -> Void,
        latestTranscript: @escaping @MainActor () -> String,
        copy: @escaping @MainActor (String) -> Bool,
        polish: @escaping @MainActor (String) async -> (text: String, suffix: String),
        save: @escaping @MainActor (String, String, EngineTag) -> Bool,
        didSave: @escaping @MainActor () -> Void,
        mark: @escaping @MainActor (String, [String: Any]) -> Void,
        trace: @escaping @MainActor (String, [String: Any]) -> Void,
        saveFailedMessage: String = "Transcript could not be saved."
    ) {
        self.takeDecodeTelemetry = takeDecodeTelemetry
        self.trimOnsetResidue = trimOnsetResidue
        self.endSurface = endSurface
        self.latestTranscript = latestTranscript
        self.copy = copy
        self.polish = polish
        self.save = save
        self.didSave = didSave
        self.mark = mark
        self.trace = trace
        self.saveFailedMessage = saveFailedMessage
    }
}

/// Turns captured audio into a saved transcript or command. The capture file is removed only
/// after the transcript is saved, or when the spoken command says there is nothing to keep.
public enum DictationFinalizer {
    private struct TranscriptionCancelled: Error {}
    private struct TranscriptPersistenceFailed: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    public static func actionTraceName(_ action: IOSVoiceCommandAction?) -> String {
        guard let action else { return "none" }
        switch action {
        case .cancelTranscript: return "cancel"
        case .copyTranscript: return "copy"
        case .copyTranscriptAndPromptSend: return "copy_and_prompt_send"
        case .openApp(let target): return "open_\(target.rawValue)"
        case .runShortcut: return "run_shortcut"
        }
    }

    private static func isExternalLaunch(_ action: IOSVoiceCommandAction) -> Bool {
        switch action {
        case .openApp, .runShortcut: return true
        default: return false
        }
    }

    @MainActor
    public static func run<EngineTag: Equatable & Sendable>(
        sessionID: String,
        parser: IOSVoiceCommandParser,
        cleanupURL: URL?,
        forcedAction: IOSVoiceCommandAction? = nil,
        kwsOnsetCut: Bool = false,
        predecodedResult: DictationDecode<EngineTag>? = nil,
        ownership: (@MainActor @Sendable () -> Bool)? = nil,
        services: DictationFinalizeServices<EngineTag>,
        decode: @escaping @MainActor () async throws -> DictationDecode<EngineTag>
    ) async -> DictationStopOutcome<EngineTag> {
        func requireOwnership() throws {
            guard !Task.isCancelled, ownership?() ?? true else {
                throw TranscriptionCancelled()
            }
        }

        do {
            try requireOwnership()
        } catch {
            return .cancelled(sessionID: sessionID)
        }
        let transcriptionStartedAt = CFAbsoluteTimeGetCurrent()
        let decodeStartedAt = transcriptionStartedAt
        let result: DictationDecode<EngineTag>
        var modelWaitMS = 0
        var pendingPredecodedResult = predecodedResult
        func decodeAndTrackWait() async throws -> (DictationDecode<EngineTag>, [String: Any]) {
            if let predecoded = pendingPredecodedResult {
                pendingPredecodedResult = nil
                return (predecoded, [:])
            }
            do {
                let r = try await decode()
                try requireOwnership()
                let telemetry = await services.takeDecodeTelemetry()
                try requireOwnership()
                modelWaitMS += telemetry.waitMS
                return (r, telemetry.fields)
            } catch {
                let telemetry = await services.takeDecodeTelemetry()
                try requireOwnership()
                modelWaitMS += telemetry.waitMS
                throw error
            }
        }
        func removeCapture() {
            if let cleanupURL { try? FileManager.default.removeItem(at: cleanupURL) }
        }
        func assembledRawText(_ rawText: String) -> String {
            guard kwsOnsetCut else {
                return rawText.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let stripped = services.trimOnsetResidue(rawText) ?? rawText
            return stripped.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        do {
            var first: DictationDecode<EngineTag>
            var firstDiagnostics: [String: Any]
            do {
                let attempt = try await decodeAndTrackWait()
                first = attempt.0
                firstDiagnostics = attempt.1
            } catch {
                if error is TranscriptionCancelled { throw error }
                services.trace("transcription_retry", [
                    "session_id": sessionID,
                    "error": error.localizedDescription,
                ])
                try await Task.sleep(nanoseconds: 250_000_000)
                try requireOwnership()
                let attempt = try await decodeAndTrackWait()
                first = attempt.0
                firstDiagnostics = attempt.1
            }
            let text = assembledRawText(first.text)
            guard !text.isEmpty else {
                try requireOwnership()
                var emptyFields = firstDiagnostics
                emptyFields["session_id"] = sessionID
                emptyFields["attempt"] = 1
                emptyFields["model_wait_ms"] = modelWaitMS
                services.trace("transcription_empty", emptyFields)
                await services.endSurface(.noWords)
                try requireOwnership()
                return .empty(sessionID: sessionID, audioURL: cleanupURL)
            }
            result = first
            let decodeMS = max(0, Int((CFAbsoluteTimeGetCurrent() - decodeStartedAt) * 1_000) - modelWaitMS)
            var commandResult = parser.parse(text)
            if let forcedAction {
                // The spoken command already chose the action, so words left empty by the parser
                // are dictation, unless they are that same command or one with a wake word.
                let tookDictation = commandResult.transcriptText.isEmpty && commandResult.action != forcedAction
                    && text.contains { $0.isLetter || $0.isNumber } && !parser.isWakeCommand(text)
                commandResult = IOSVoiceCommandResult(
                    transcriptText: tookDictation ? text : commandResult.transcriptText,
                    action: forcedAction
                )
            }

            if commandResult.action == .cancelTranscript {
                try requireOwnership()
                removeCapture()
                services.trace("transcription_discarded", [
                    "session_id": sessionID,
                    "engine": result.engineName,
                ])
                await services.endSurface(.discarded)
                try requireOwnership()
                return .cancelled(sessionID: sessionID)
            }

            if let action = commandResult.action,
               commandResult.transcriptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
               isExternalLaunch(action) {
                try requireOwnership()
                // A shortcut name is free text, so it may have been dictation: keep the words.
                if case .runShortcut = action {
                    guard services.save(text, text, result.engine) else {
                        throw TranscriptPersistenceFailed(message: services.saveFailedMessage)
                    }
                    services.didSave()
                    try requireOwnership()
                }
                removeCapture()
                await services.endSurface(.commandReady)
                try requireOwnership()
                return .commandOnly(action: action, sessionID: sessionID)
            }

            if commandResult.transcriptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                guard let action = commandResult.action else {
                    try requireOwnership()
                    await services.endSurface(.noWords)
                    try requireOwnership()
                    return .empty(sessionID: sessionID, audioURL: cleanupURL)
                }
                try requireOwnership()
                removeCapture()
                let copiedText = services.latestTranscript()
                var clipboardCopied = false
                if action == .copyTranscript || action == .copyTranscriptAndPromptSend {
                    try requireOwnership()
                    clipboardCopied = services.copy(copiedText)
                }
                await services.endSurface(
                    copiedText.isEmpty
                        ? .noTranscriptToCopy(preview: copiedText)
                        : (clipboardCopied ? .copied(preview: copiedText) : .ready(preview: copiedText))
                )
                try requireOwnership()
                return .commandOnly(action: action, sessionID: sessionID)
            }

            let transcriptForSave = commandResult.transcriptText
            let polishStartedAt = CFAbsoluteTimeGetCurrent()
            try requireOwnership()
            services.mark("polish_started", [:])
            let polished = await services.polish(transcriptForSave)
            services.mark("polish_done", ["polish_suffix": polished.suffix])
            try requireOwnership()
            let polishMS = Int((CFAbsoluteTimeGetCurrent() - polishStartedAt) * 1_000)
            try requireOwnership()
            guard services.save(transcriptForSave, polished.text, result.engine) else {
                throw TranscriptPersistenceFailed(message: services.saveFailedMessage)
            }
            // At once: a missing capture tells the pipeline the transcript was saved.
            removeCapture()
            services.mark("saved", [:])
            services.didSave()
            try requireOwnership()
            let clipboardCopied = services.copy(polished.text)
            services.mark("clipboard_copied", [:])
            services.trace("transcription_ready", [
                "session_id": sessionID,
                "engine": result.engineName,
                "engine_tag": result.engineTagName,
                "reason": "system_surface",
                "decode_ms": decodeMS,
                "model_wait_ms": modelWaitMS,
                "polish_ms": polishMS,
                "total_ms": Int((CFAbsoluteTimeGetCurrent() - transcriptionStartedAt) * 1_000),
                "chars": polished.text.count,
                "polish_suffix": polished.suffix,
                "action": actionTraceName(commandResult.action),
                "wake_in_text": parser.containsWakeVariant(text),
            ])
            await services.endSurface(clipboardCopied ? .copied(preview: polished.text) : .ready(preview: polished.text))
            try requireOwnership()
            return .copied(
                text: transcriptForSave,
                sessionID: sessionID,
                engine: result.engine,
                action: commandResult.action
            )
        } catch is TranscriptionCancelled {
            return .cancelled(sessionID: sessionID)
        } catch {
            guard !Task.isCancelled, ownership?() ?? true else {
                return .cancelled(sessionID: sessionID)
            }
            services.trace("transcription_failed", [
                "session_id": sessionID,
                "error": error.localizedDescription,
                "error_type": String(reflecting: type(of: error)),
            ])
            await services.endSurface(.failed)
            let audioURL = cleanupURL.flatMap {
                FileManager.default.fileExists(atPath: $0.path) ? $0 : nil
            }
            return .failed(
                status: error.localizedDescription,
                sessionID: sessionID,
                audioURL: audioURL
            )
        }
    }
}
