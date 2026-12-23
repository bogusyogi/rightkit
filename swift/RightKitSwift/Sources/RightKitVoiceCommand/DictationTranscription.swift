import Foundation
import RightKitStore

/// The on-device engine that produced a transcript.
public enum DictationSpeechEngine: Equatable, Sendable {
    case parakeetCoreML
    case whisperCoreML

    public var tag: TranscriptEngineTag {
        switch self {
        case .parakeetCoreML, .whisperCoreML: return .localModel
        }
    }
}

/// One on-device decode.
public struct DictationTranscription: Equatable, Sendable {
    public let text: String
    public let engine: DictationSpeechEngine

    public init(text: String, engine: DictationSpeechEngine) {
        self.text = text
        self.engine = engine
    }

    /// The finalizer's input. `engineName` is the host's label for the engine.
    public func decode(engineName: String) -> DictationDecode<TranscriptEngineTag> {
        DictationDecode(
            text: text,
            engine: engine.tag,
            engineName: engineName,
            engineTagName: engine.tag.rawValue
        )
    }
}
