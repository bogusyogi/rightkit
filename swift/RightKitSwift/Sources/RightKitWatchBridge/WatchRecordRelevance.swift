import Foundation

/// How strongly a record widget asks to be surfaced.
public struct WatchRecordRelevance: Equatable, Sendable {
    public let score: Float
    public let duration: TimeInterval

    public static func forState(isRecording: Bool, pendingCount: Int) -> WatchRecordRelevance? {
        if isRecording {
            return WatchRecordRelevance(score: 100, duration: 60)
        }
        guard pendingCount > 0 else { return nil }
        return WatchRecordRelevance(score: 75, duration: min(TimeInterval(max(pendingCount, 1) * 60), 300))
    }
}
