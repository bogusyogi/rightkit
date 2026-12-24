#if !os(watchOS) // RightKitSpeech is iOS/macOS
import Foundation
import RightKitStore

/// What the try-out page shows: only a transcript made since the page last took its baseline.
public struct OnboardingTryOut: Equatable, Sendable {
    private var baseline: UUID?

    public init() {}

    /// `items` is newest first.
    public mutating func reset<Item: TranscriptHistoryItem>(in items: [Item]) {
        baseline = items.first?.id
    }

    public func text<Item: TranscriptHistoryItem>(in items: [Item]) -> String {
        TranscriptHistoryList.newestText(in: items, after: baseline)
    }
}
#endif
