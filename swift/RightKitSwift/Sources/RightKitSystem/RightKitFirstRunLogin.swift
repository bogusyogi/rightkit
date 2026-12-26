import Foundation

/// Turning on launch at login once, on the first launch of an installed copy.
public enum RightKitFirstRunLogin {
    /// True once: on the first call from a copy under /Applications, which `key` then records.
    public static func claim(bundlePath: String, key: String, in defaults: UserDefaults = .standard) -> Bool {
        guard bundlePath.hasPrefix("/Applications/"), !defaults.bool(forKey: key) else { return false }
        defaults.set(true, forKey: key)
        return true
    }
}
