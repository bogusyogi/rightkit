import Foundation

public enum DeepLinkComponent {
    /// Percent-encodes everything outside the unreserved set, so a value cannot add a path or query part.
    public static func encoded(_ value: String) -> String? {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        return value.addingPercentEncoding(withAllowedCharacters: allowed)
    }
}
