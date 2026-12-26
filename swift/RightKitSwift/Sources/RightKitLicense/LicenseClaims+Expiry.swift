import Foundation

extension LicenseClaims {
    /// The day the license ends; nil for the far-future value that stands for no expiry.
    public var expiryDate: Date? {
        Int64(expiresAt) < 4_000_000_000 ? Date(timeIntervalSince1970: TimeInterval(expiresAt)) : nil
    }
}
