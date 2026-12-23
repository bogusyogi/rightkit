import Foundation

/// A switch read from an Info.plist: a Boolean, or "yes", "true" or "1" as text. Anything else is off.
public enum InfoPlistFlag {
    public static func isOn(_ key: String, in info: [String: Any] = Bundle.main.infoDictionary ?? [:]) -> Bool {
        switch info[key] {
        case let flag as Bool:
            return flag
        case let text as String:
            return ["yes", "true", "1"].contains(text.trimmingCharacters(in: .whitespaces).lowercased())
        default:
            return false
        }
    }
}
