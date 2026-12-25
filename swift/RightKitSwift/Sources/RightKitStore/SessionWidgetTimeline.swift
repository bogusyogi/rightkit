// The timeline of a widget over `SessionWidgetSnapshotStore`. The widget views stay with the host.
#if canImport(WidgetKit)
import Foundation
import WidgetKit

public struct SessionWidgetEntry: TimelineEntry {
    public let date: Date
    public let snapshot: WidgetSnapshot
    /// Set when the shared snapshot could not be read; `snapshot` is then empty.
    public let errorMessage: String?

    public init(date: Date, snapshot: WidgetSnapshot, errorMessage: String? = nil) {
        self.date = date
        self.snapshot = snapshot
        self.errorMessage = errorMessage
    }
}

/// What a session widget's list can say. A snapshot that could not be read is its own state, not an empty one.
public enum SessionWidgetContent: Equatable, Sendable {
    case unavailable(String)
    /// Nothing listed, and too old to say there is nothing.
    case needsRefresh
    case empty
    case sessions([WidgetSession], isStale: Bool)
}

extension SessionWidgetEntry {
    public func content(at date: Date = Date()) -> SessionWidgetContent {
        if let errorMessage { return .unavailable(errorMessage) }
        let isStale = snapshot.isStale(at: date)
        if snapshot.recentSessions.isEmpty { return isStale ? .needsRefresh : .empty }
        return .sessions(snapshot.recentSessions, isStale: isStale)
    }

    /// The sessions in `group`, or nil when the snapshot could not be read: zero would claim none wait.
    public func count(in group: SessionInboxGroup) -> Int? {
        errorMessage == nil ? snapshot.count(in: group) : nil
    }

    public var attentionCount: Int? { count(in: .needsYou) }
}

public struct SessionWidgetTimelineProvider: TimelineProvider, Sendable {
    static let refreshInterval: TimeInterval = 15 * 60

    private let store: SessionWidgetSnapshotStore
    private let unavailableMessage: String

    public init(store: SessionWidgetSnapshotStore, unavailableMessage: String) {
        self.store = store
        self.unavailableMessage = unavailableMessage
    }

    public func placeholder(in context: Context) -> SessionWidgetEntry {
        SessionWidgetEntry(date: Date(), snapshot: .empty)
    }

    public func getSnapshot(in context: Context, completion: @escaping (SessionWidgetEntry) -> Void) {
        completion(entry(at: Date()))
    }

    public func getTimeline(in context: Context, completion: @escaping (Timeline<SessionWidgetEntry>) -> Void) {
        let now = Date()
        completion(Timeline(entries: [entry(at: now)], policy: .after(now.addingTimeInterval(Self.refreshInterval))))
    }

    func entry(at date: Date, defaults: UserDefaults? = nil) -> SessionWidgetEntry {
        do {
            return SessionWidgetEntry(date: date, snapshot: try store.load(defaults: defaults))
        } catch {
            return SessionWidgetEntry(date: date, snapshot: .empty, errorMessage: unavailableMessage)
        }
    }
}
#endif
