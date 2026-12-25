#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import os
import RightKitSpeech
import RightKitVoiceCommand

/// What on-device transcription throws. The host words each case with its own `LocalizedError`
/// conformance.
public enum DictationTranscriberError: Error, Equatable, Sendable {
    case emptyTranscript
    case localDecodeFailed(String)
    case localModelRequired

    /// The recording held no words.
    public static func isNoSpeech(_ error: any Error) -> Bool {
        if case DictationTranscriberError.emptyTranscript = error { return true }
        return false
    }

    /// Nothing can be decoded until a speech model is installed.
    public static func isModelRequired(_ error: any Error) -> Bool {
        if case DictationTranscriberError.localModelRequired = error { return true }
        return false
    }
}

/// The user's chosen catalogue model decoding on device, as ``DictationTranscription``s.
public struct DictationTranscriber<Model: SpeechCatalogModel>: Sendable {
    public typealias WarmOutcome = OnDeviceSpeechSession<Model>.WarmOutcome

    private let session: OnDeviceSpeechSession<Model>
    private let vocabulary: @Sendable () -> [String]

    /// Models are installed under `storageFolderName` in Application Support. `vocabulary` is read
    /// at each decode. A failed decode is logged to `logger` and thrown as
    /// ``DictationTranscriberError/localDecodeFailed(_:)``.
    public init(
        runtime: SpeechRuntimeStore,
        storageFolderName: String,
        logger: Logger,
        vocabulary: @escaping @Sendable () -> [String],
        record: @escaping @Sendable (String, [String: Any]) -> Void
    ) {
        self.vocabulary = vocabulary
        session = OnDeviceSpeechSession(
            runtime: runtime,
            selectedModel: { Model.selected() },
            modelDirectory: { model in
                let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
                return ModelStoreLayout(root: support.appendingPathComponent(storageFolderName, isDirectory: true))
                    .modelDirectory(for: model.spec)
            },
            modelRequired: { DictationTranscriberError.localModelRequired },
            decodeFailed: { error in
                let reason = error.localizedDescription
                logger.error("Local ASR decode failed: \(reason, privacy: .private)")
                return DictationTranscriberError.localDecodeFailed(reason)
            },
            record: record
        )
    }

    @discardableResult
    public func warmForUpcomingDecode() async -> WarmOutcome {
        await session.warm()
    }

    public func transcribe(audioURL: URL) async throws -> DictationTranscription {
        transcription(try await session.transcribe(audioURL: audioURL, vocabulary: vocabulary))
    }

    public func transcribe(samples: [Float]) async throws -> DictationTranscription {
        transcription(try await session.transcribe(samples: samples, vocabulary: vocabulary))
    }

    public func transcribeStaticWindow(
        samples: [Float], alreadyConditioned: Bool = false, generation: UInt64? = nil
    ) async throws -> DictationTranscription {
        transcription(try await session.transcribeStaticWindow(
            samples: samples, alreadyConditioned: alreadyConditioned, generation: generation,
            vocabulary: vocabulary))
    }

    public func needsLocalModelBeforeRecording() -> Bool {
        session.needsModel
    }

    /// Starts warming in the background; `observing` brackets the warm for the host.
    public func triggerWarm(
        source: String,
        observing: (begin: @MainActor () -> Void, end: @MainActor () -> Void)? = nil
    ) {
        session.triggerWarm(source: source, observing: observing)
    }

    private func transcription(_ decoded: (text: String, model: Model)) -> DictationTranscription {
        DictationTranscription(text: decoded.text, engine: DictationSpeechEngine(decoded.model.engineKind))
    }
}
#endif
