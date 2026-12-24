#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// A host's speech model list as a `String` enum. The host gives the cases, their names and artifacts and
/// the values below; the rules that follow from them are here.
public protocol SpeechCatalogModel: ModelSetupModel, SpeechRuntimeModelRepresenting, RawRepresentable
where RawValue == String {
    /// The choice when nothing (or an unknown id) is stored.
    static var defaultModel: Self { get }
    /// The `UserDefaults` key of the user's choice.
    static var selectedDefaultsKey: String { get }
    /// Backends with this prefix are free; every other model needs the paid entitlement.
    static var freeBackendPrefix: String { get }
    /// Earlier installs. A model replaces those that share its backend.
    static var retiredCatalog: [ModelArtifactSpec] { get }
}

public extension SpeechCatalogModel {
    var modelID: String { rawValue }
    var runtimeModelID: String { rawValue }
    var engineKind: SpeechEngineKind { spec.backend.hasPrefix("whisper") ? .whisper : .parakeet }
    var requiresPro: Bool { !spec.backend.hasPrefix(Self.freeBackendPrefix) }
    var retiredSpecs: [ModelArtifactSpec] { Self.retiredCatalog.filter { $0.backend == spec.backend } }

    static func selected(in defaults: UserDefaults = .standard) -> Self {
        stored(in: defaults, key: selectedDefaultsKey, fallback: defaultModel)
    }

    func save(in defaults: UserDefaults = .standard) {
        store(in: defaults, key: Self.selectedDefaultsKey)
    }
}
#endif
