import Foundation

public enum LicenseKeyFormat {
    /// A typed or pasted key as the license server expects it: uppercase, no whitespace.
    public static func normalize(_ raw: String) -> String {
        raw.uppercased().replacingOccurrences(of: #"\s+"#, with: "", options: .regularExpression)
    }
}
