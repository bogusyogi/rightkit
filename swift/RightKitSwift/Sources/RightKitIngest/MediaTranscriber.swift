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
}

enum MediaTranscriber {
    /// The engine is fed raw audio; dictation-style conditioning is off. No
    /// vocabulary bias.
    static var parakeetOptions: ParakeetOptions {
        var options = ParakeetOptions()
        options.conditioningPolicy = "raw"
        return options
    }

    private static func engine(at model: URL) throws -> any SpeechTranscribing {
        try LoadedParakeet.shared.engine(at: model) {
            try ParakeetEngine(modelDirectory: model, options: parakeetOptions, requireReadyMarker: true)
        }
    }

    static func extract(
        fileURL: URL,
        context: JobContext,
        configuration: IngestConfiguration
    ) async throws -> (text: String, engine: ASREngine) {
        guard let model = context.parakeetModel else { throw configuration.error(.speechModelMissing) }
        do {
            return (try await engine(at: model).transcribe(fileURL: fileURL), .parakeet)
        } catch {
            throw TranscribeFailure.map(error, configuration: configuration)
        }
    }
}
#endif
