#if !os(watchOS)
import Foundation
import RightKitSpeech

enum TranscribeFailure {
    /// Maps RightKitSpeech failures onto the host's wording. Anything without a
    /// dedicated case passes through unchanged.
    static func map(_ error: Error, configuration: IngestConfiguration) -> Error {
        guard let speech = error as? SpeechError else { return error }
        switch speech {
        case .noAudioTrack: return configuration.error(.noAudioTrack)
        case .decodeFailed(let reason): return configuration.error(.decodeFailed(reason))
        case .modelNotReady: return configuration.error(.speechModelMissing)
        default: return speech
        }
    }
}

/// Keeps one loaded Parakeet engine. Loading it (four Core ML stages, ~425 MB)
/// is the expensive part; `ParakeetEngine` serializes its own decodes, so
/// sharing it across jobs is safe. A new model directory drops the old engine.
final class LoadedParakeet: @unchecked Sendable {
    static let shared = LoadedParakeet()

    private let lock = NSLock()
    private let cache = SpeechEngineCache()
    private var path: String?

    func engine(at directory: URL, load: () throws -> any SpeechTranscribing) throws -> any SpeechTranscribing {
        let key = directory.standardizedFileURL.path
        lock.lock()
        defer { lock.unlock() }
        if path != key { cache.removeAll() }
        path = key
        return try cache.engine(for: key, build: load)
    }

    func invalidate() {
        lock.lock()
        defer { lock.unlock() }
        cache.removeAll()
    }
}

enum MediaTranscriber {
    /// The engine is fed raw audio; dictation-style conditioning is off. No
    /// vocabulary bias.
    static var parakeetOptions: ParakeetOptions {
        var options = ParakeetOptions()
        options.conditioningPolicy = "raw"
        return options
    }

    /// Resolves the requested engine, falling back only when the requested one
    /// cannot run, and reports which one actually did the work, so a transcript
    /// is never silently attributed to the wrong engine.
    static func resolve(
        _ engine: ASREngine,
        parakeetModel: URL?,
        appleTranscriber: (@Sendable (URL) async throws -> String)?,
        configuration: IngestConfiguration
    ) throws -> (engine: ASREngine, transcribe: @Sendable (URL) async throws -> String) {
        switch engine {
        case .parakeet:
            return try loadParakeet(parakeetModel, configuration: configuration)
        case .apple:
            if let appleTranscriber { return (.apple, appleTranscriber) }
            guard parakeetModel != nil else { throw configuration.error(.noTranscriptionEngine) }
            return try loadParakeet(parakeetModel, configuration: configuration)
        }
    }

    private static func loadParakeet(
        _ model: URL?,
        configuration: IngestConfiguration
    ) throws -> (engine: ASREngine, transcribe: @Sendable (URL) async throws -> String) {
        guard let model else { throw configuration.error(.speechModelMissing) }
        do {
            let loaded = try LoadedParakeet.shared.engine(at: model) {
                try ParakeetEngine(
                    modelDirectory: model,
                    options: parakeetOptions,
                    requireReadyMarker: true
                )
            }
            return (.parakeet, { try await loaded.transcribe(fileURL: $0) })
        } catch {
            throw TranscribeFailure.map(error, configuration: configuration)
        }
    }

    static func extract(
        fileURL: URL,
        context: JobContext,
        configuration: IngestConfiguration
    ) async throws -> (text: String, engine: ASREngine) {
        let resolved = try resolve(
            context.asrEngine,
            parakeetModel: context.parakeetModel,
            appleTranscriber: context.appleTranscriber,
            configuration: configuration
        )
        do {
            let text = try await resolved.transcribe(fileURL)
            return (text, resolved.engine)
        } catch {
            throw TranscribeFailure.map(error, configuration: configuration)
        }
    }
}
#endif
