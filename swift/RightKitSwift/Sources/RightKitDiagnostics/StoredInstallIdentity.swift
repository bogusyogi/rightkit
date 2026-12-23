import Foundation

/// A random per-install identifier, created on first use and kept in `UserDefaults` under the host's key.
public enum StoredInstallIdentity {
    public static func current(key: String, userDefaults: UserDefaults = .standard) -> String {
        if let existing = userDefaults.string(forKey: key), !existing.isEmpty {
            return existing
        }
        let generated = UUID().uuidString
        userDefaults.set(generated, forKey: key)
        return generated
    }
}
