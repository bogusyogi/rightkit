import Foundation
import RightKitStore
import UniformTypeIdentifiers

/// A share import that could not be completed. The host supplies the wording.
public enum PendingImportError: Error, Equatable, Sendable {
    case emptyText
    case missingFile
    case unsupportedFile
    case historyWriteFailed
}

public struct PendingImportConfiguration: Sendable {
    public var textSource: String
    public var audioSource: String
    public var documentSource: String
    public var failureSource: String
    /// Prefix of the history entry written for a failed item.
    public var failureTextPrefix: String
    /// Only staged files whose path contains this are deleted after acknowledgement.
    public var stagedPathMarker: String
    public var trace: @Sendable (String, [String: Any]) -> Void

    public init(
        textSource: String,
        audioSource: String,
        documentSource: String,
        failureSource: String,
        failureTextPrefix: String,
        stagedPathMarker: String,
        trace: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in }
    ) {
        self.textSource = textSource
        self.audioSource = audioSource
        self.documentSource = documentSource
        self.failureSource = failureSource
        self.failureTextPrefix = failureTextPrefix
        self.stagedPathMarker = stagedPathMarker
        self.trace = trace
    }
}

/// The host's queue and media work. The queue closures wrap the host's `SharedImportQueue`.
public struct PendingImportHandlers: Sendable {
    public struct Transcription: Sendable {
        public var text: String
        public var rawText: String
        public var engine: String

        public init(text: String, rawText: String, engine: String) {
            self.text = text
            self.rawText = rawText
            self.engine = engine
        }

        /// A decode as history keeps it: trimmed text beside the raw one. A blank decode throws `empty`.
        public static func decoded(_ rawText: String, engine: String, empty: any Error) throws -> Transcription {
            let text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { throw empty }
            return Transcription(text: text, rawText: rawText, engine: engine)
        }
    }

    /// Handlers over the share queue `queue` builds.
    public init(
        queue: @escaping @Sendable () -> SharedImportQueue,
        importAudio: @escaping @Sendable (URL) async throws -> URL,
        transcribe: @escaping @Sendable (URL) async throws -> Transcription,
        importDocument: @escaping @Sendable (URL, UUID, String, [String: String], TranscriptFileLibrary) async throws -> Void
    ) {
        self.init(
            pending: { try queue().pending() },
            acknowledge: { try queue().acknowledge($0) },
            markFailed: { try queue().markFailed($0, error: $1) },
            importAudio: importAudio,
            transcribe: transcribe,
            importDocument: importDocument
        )
    }

    public var pending: @Sendable () throws -> [PendingSharePayload]
    public var acknowledge: @Sendable (UUID) throws -> Void
    public var markFailed: @Sendable (UUID, Error) throws -> Void
    /// Copies shared audio into the app and returns the copy.
    public var importAudio: @Sendable (URL) async throws -> URL
    /// Must throw for an empty transcript.
    public var transcribe: @Sendable (URL) async throws -> Transcription
    /// `(file, id, source, metadata, library)`.
    public var importDocument: @Sendable (URL, UUID, String, [String: String], TranscriptFileLibrary) async throws -> Void

    public init(
        pending: @escaping @Sendable () throws -> [PendingSharePayload],
        acknowledge: @escaping @Sendable (UUID) throws -> Void,
        markFailed: @escaping @Sendable (UUID, Error) throws -> Void,
        importAudio: @escaping @Sendable (URL) async throws -> URL,
        transcribe: @escaping @Sendable (URL) async throws -> Transcription,
        importDocument: @escaping @Sendable (URL, UUID, String, [String: String], TranscriptFileLibrary) async throws -> Void
    ) {
        self.pending = pending
        self.acknowledge = acknowledge
        self.markFailed = markFailed
        self.importAudio = importAudio
        self.transcribe = transcribe
        self.importDocument = importDocument
    }
}

/// Drains the share-extension queue into transcript history. An item is acknowledged only once
/// history holds a completed record for it; a failed item stays queued and gets a failure entry.
public actor PendingImportProcessor {
    private var isProcessing = false
    private let configuration: PendingImportConfiguration
    private let handlers: PendingImportHandlers

    public init(configuration: PendingImportConfiguration, handlers: PendingImportHandlers) {
        self.configuration = configuration
        self.handlers = handlers
    }

    public func processPending(into library: TranscriptFileLibrary) async {
        guard !isProcessing else { return }
        isProcessing = true
        defer { isProcessing = false }

        let payloads: [PendingSharePayload]
        do {
            payloads = try handlers.pending()
        } catch {
            configuration.trace("share_import_queue_read_failed", [
                "error": String(error.localizedDescription.prefix(200)),
            ])
            return
        }
        for payload in payloads {
            if completeAlreadySaved(payload, in: library) {
                if acknowledge(payload) { removeStagedFile(for: payload) }
                continue
            }
            do {
                try await process(payload, into: library)
                if acknowledge(payload) { removeStagedFile(for: payload) }
            } catch {
                if completeAlreadySaved(payload, in: library) {
                    if acknowledge(payload) { removeStagedFile(for: payload) }
                    continue
                }
                do {
                    try handlers.markFailed(payload.id, error)
                } catch {
                    configuration.trace("share_import_queue_failure_update_failed", [
                        "id": payload.id.uuidString,
                        "error": String(error.localizedDescription.prefix(200)),
                    ])
                }
                do {
                    try recordFailure(payload, error: error, into: library)
                } catch {
                    configuration.trace("share_import_failure_status_write_failed", [
                        "id": payload.id.uuidString,
                        "error": String(error.localizedDescription.prefix(200)),
                    ])
                }
            }
        }
    }

    private func process(_ payload: PendingSharePayload, into library: TranscriptFileLibrary) async throws {
        var copiedAudioURL: URL?
        var historyWasWritten = false
        do {
            if let text = payload.text {
                let cleaned = text.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !cleaned.isEmpty else { throw PendingImportError.emptyText }
                _ = try library.upsert(
                    id: payload.id,
                    text: cleaned,
                    rawText: cleaned,
                    source: configuration.textSource,
                    metadata: [
                        "importState": "completed",
                        "importType": payload.typeIdentifier ?? UTType.plainText.identifier,
                    ]
                )
                historyWasWritten = true
                try verifyCompleted(payload.id, text: cleaned, in: library)
                return
            }

            guard let fileURL = payload.fileURL.flatMap(URL.init(string:)),
                  fileURL.isFileURL,
                  FileManager.default.fileExists(atPath: fileURL.path) else {
                throw PendingImportError.missingFile
            }

            let type = payload.typeIdentifier.flatMap { UTType($0) }
            if type?.conforms(to: .audio) == true {
                let importedURL = try await handlers.importAudio(fileURL)
                copiedAudioURL = importedURL
                let result = try await handlers.transcribe(importedURL)
                _ = try library.upsert(
                    id: payload.id,
                    text: result.text,
                    rawText: result.rawText,
                    source: configuration.audioSource,
                    audioURL: importedURL,
                    metadata: [
                        "importState": "completed",
                        "importType": type?.identifier ?? UTType.audio.identifier,
                        "engine": result.engine,
                    ]
                )
                historyWasWritten = true
                try verifyCompleted(payload.id, text: result.text, requiresAudio: true, in: library)
                return
            }

            guard type?.conforms(to: .pdf) == true || type?.conforms(to: .image) == true else {
                throw PendingImportError.unsupportedFile
            }
            try await handlers.importDocument(
                fileURL,
                payload.id,
                configuration.documentSource,
                ["importType": type?.identifier ?? "public.data"],
                library
            )
            historyWasWritten = true
            guard let saved = library.all().first(where: { $0.id == payload.id }) else {
                throw PendingImportError.historyWriteFailed
            }
            try verifyCompleted(payload.id, text: saved.text, in: library)
        } catch {
            if !historyWasWritten, let copiedAudioURL {
                try? FileManager.default.removeItem(at: copiedAudioURL)
            }
            throw error
        }
    }

    private func completeAlreadySaved(_ payload: PendingSharePayload, in library: TranscriptFileLibrary) -> Bool {
        guard let saved = library.all().first(where: { $0.id == payload.id }) else { return false }
        return saved.metadata["importState"] == "completed"
            && [configuration.textSource, configuration.audioSource, configuration.documentSource].contains(saved.source)
    }

    private func acknowledge(_ payload: PendingSharePayload) -> Bool {
        do {
            try handlers.acknowledge(payload.id)
            return true
        } catch {
            configuration.trace("share_import_queue_ack_failed", [
                "id": payload.id.uuidString,
                "error": String(error.localizedDescription.prefix(200)),
            ])
            return false
        }
    }

    private func verifyCompleted(
        _ id: UUID,
        text: String,
        requiresAudio: Bool = false,
        in library: TranscriptFileLibrary
    ) throws {
        guard let saved = library.all().first(where: { $0.id == id }),
              saved.text == text,
              saved.metadata["importState"] == "completed" else {
            throw PendingImportError.historyWriteFailed
        }
        if requiresAudio {
            guard let audioURL = library.audioURL(for: saved),
                  FileManager.default.fileExists(atPath: audioURL.path) else {
                throw PendingImportError.historyWriteFailed
            }
        }
    }

    private func recordFailure(_ payload: PendingSharePayload, error: Error, into library: TranscriptFileLibrary) throws {
        let message = String(error.localizedDescription.prefix(300))
        _ = try library.upsert(
            id: payload.id,
            text: "\(configuration.failureTextPrefix)\(message)",
            rawText: "",
            source: configuration.failureSource,
            metadata: [
                "importState": "failed",
                "importType": payload.typeIdentifier ?? "unknown",
                "error": message,
            ]
        )
    }

    private func removeStagedFile(for payload: PendingSharePayload) {
        guard let path = payload.fileURL.flatMap(URL.init(string:))?.path,
              path.contains(configuration.stagedPathMarker) else { return }
        try? FileManager.default.removeItem(atPath: path)
    }
}
