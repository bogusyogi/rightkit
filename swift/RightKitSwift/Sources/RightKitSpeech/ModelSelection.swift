#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation

/// The user's model choice, stored as the model's raw value under a host-owned defaults key.
public extension ModelSetupModel where Self: RawRepresentable, Self.RawValue == String {
    /// The stored model, or `fallback` when nothing (or an unknown id) is stored.
    static func stored(in defaults: UserDefaults, key: String, fallback: Self) -> Self {
        defaults.string(forKey: key).flatMap(Self.init(rawValue:)) ?? fallback
    }

    func store(in defaults: UserDefaults, key: String) {
        defaults.set(rawValue, forKey: key)
    }
}

public extension ModelDownloadAuthorization {
    /// A bearer download for a paid model: `token` is presented as is, only while `isEntitled` is true and
    /// the token is not blank. Otherwise throws `failure`.
    static func entitledBearer(
        token: String?,
        isEntitled: Bool,
        otherwise failure: @autoclosure () -> any Error
    ) throws -> ModelDownloadAuthorization {
        guard isEntitled, let token,
              !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw failure()
        }
        return .bearer(token)
    }
}
#endif
