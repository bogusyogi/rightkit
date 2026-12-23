import Foundation

/// The speech engine that wrote a transcript, as saved with it. New transcripts are always `parakeet`.
public enum ASREngine: String, Codable, Identifiable, Sendable {
    /// Apple's speech engine, which no longer runs (rightkit#978). Kept so that older transcripts still load.
    case apple
    /// Parakeet TDT Core ML, shared with sibling apps when installed.
    case parakeet

    public var id: String { rawValue }
}
