// The timeline of a record widget. The widget views stay with the host.
#if canImport(WidgetKit)
import Foundation
import WidgetKit

public struct WatchRecordWidgetEntry: TimelineEntry {
    public let date: Date
    public let state: WatchRecordWidgetState

    public init(date: Date, state: WatchRecordWidgetState) {
        self.date = date
        self.state = state
    }

    public var isRecording: Bool { state.isRecording }
    public var pendingCount: Int { state.pendingCount }
    public var relevance: TimelineEntryRelevance? {
        state.relevance.map { TimelineEntryRelevance(score: $0.score, duration: $0.duration) }
    }
}

public struct WatchRecordWidgetProvider: TimelineProvider, Sendable {
    private let snapshot: @Sendable () -> WatchRecordingStateSnapshot?

    public init(snapshot: @escaping @Sendable () -> WatchRecordingStateSnapshot?) {
        self.snapshot = snapshot
    }

    public func placeholder(in context: Context) -> WatchRecordWidgetEntry {
        WatchRecordWidgetEntry(date: .now, state: WatchRecordWidgetState(nil))
    }

    public func getSnapshot(in context: Context, completion: @escaping (WatchRecordWidgetEntry) -> Void) {
        completion(entry())
    }

    public func getTimeline(in context: Context, completion: @escaping (Timeline<WatchRecordWidgetEntry>) -> Void) {
        completion(Timeline(
            entries: [entry()],
            policy: .after(Date(timeIntervalSinceNow: WatchRecordWidgetState.refreshInterval))
        ))
    }

    private func entry() -> WatchRecordWidgetEntry {
        WatchRecordWidgetEntry(date: .now, state: WatchRecordWidgetState(snapshot()))
    }
}
#endif
