import Combine
import Foundation

/// Which transcription engine runs. Both are on-device; this exists so the
/// Apple-vs-Parakeet comparison can be made on real hardware with real
/// content, rather than argued. Persisted in the App Group so the choice
/// survives relaunch.
public enum ASREngine: String, Codable, CaseIterable, Identifiable, Sendable {
    /// Apple SpeechAnalyzer/SpeechTranscriber (iOS 26+). Zero download.
    case apple
    /// The desktop's locked model: Parakeet TDT v3 Core ML (~425 MB,
    /// shared with sibling apps when installed).
    case parakeet

    public var id: String { rawValue }
}

@MainActor
public final class ASREngineSettings: ObservableObject {
    private let key: String

    @Published public var engine: ASREngine {
        didSet { defaults.set(engine.rawValue, forKey: key) }
    }

    private let defaults: UserDefaults

    public init(configuration: IngestConfiguration, defaults: UserDefaults? = nil) {
        let store = defaults
            ?? configuration.settingsAppGroupID.flatMap { UserDefaults(suiteName: $0) }
            ?? .standard
        self.defaults = store
        key = configuration.engineDefaultsKey
        let stored = store.string(forKey: configuration.engineDefaultsKey).flatMap(ASREngine.init(rawValue:))
        // Apple is the default: it always works, with no model download precondition.
        engine = stored ?? .apple
    }
}
