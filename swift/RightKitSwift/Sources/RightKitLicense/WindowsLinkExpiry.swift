import Foundation

public extension WindowsLinkCode {
    /// `expiresAt` as a date, or nil when the server's text is not ISO 8601.
    var expiryDate: Date? { ISO8601DateFormatter().date(from: expiresAt) }
}
