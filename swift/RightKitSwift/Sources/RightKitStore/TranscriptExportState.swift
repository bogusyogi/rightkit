import Foundation

/// One history export: the file being shared, or why there is none.
public struct TranscriptExportState: Equatable, Sendable {
    public var url: URL?
    public var isSharing = false
    public var error: String?

    public init() {}

    /// Returns false, with ``error`` set, when nothing was written. `beforeSharing` runs before the
    /// share sheet is asked for.
    @discardableResult
    public mutating func finish(_ url: URL?, failureMessage: String, beforeSharing: () -> Void = {}) -> Bool {
        guard let url else {
            error = failureMessage
            return false
        }
        self.url = url
        beforeSharing()
        isSharing = true
        return true
    }

    /// Removes the temporary file once sharing is over.
    public mutating func cleanUp() {
        if let url { try? FileManager.default.removeItem(at: url) }
        url = nil
    }
}
