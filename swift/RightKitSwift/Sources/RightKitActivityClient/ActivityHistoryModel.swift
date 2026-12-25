import Foundation
import Observation
import RightKitEngineClient
import RightKitSystem

public struct ActivityHistoryRow: Codable, Identifiable, Sendable, Hashable {
    public let id: String
    public let at: Int64
    public let kind: String
    public let summary: String
    public let open: String?
}

private typealias ActivityWindow = RightKitHistoryWindow<ActivityHistoryRow, ActivityHistoryTotal>

/// The span a total covers.
public enum ActivityTotalPeriod: Sendable, Equatable {
    case week, month
}

/// What the history list has to show.
public enum ActivityListState: Sendable, Equatable {
    case loading
    /// The first read failed, so only the error shows.
    case unread
    case empty
    /// Rows are loaded, but none of the chosen kind.
    case filteredOut
    case listed
}

extension ActivityHistoryTotal {
    public var span: ActivityTotalPeriod { period == "week" ? .week : .month }
}

public struct ActivityHistoryTotal: Decodable, Sendable, Hashable {
    public let period: String
    public let from: Int64
    public let to: Int64
    public let events: Int
    public let transfers: Int
    public let movedBytes: Int64

    enum CodingKeys: String, CodingKey {
        case period, from, to, events, transfers
        case movedBytes = "moved_bytes"
    }
}

private struct ActivityPageParams: Encodable, Sendable {
    let limit: Int
    let cursor: String?
}

public struct ActivityDayGroup: Sendable {
    public let label: String
    public let rows: [ActivityHistoryRow]
}

/// The words the history model needs. The host owns them.
public struct ActivityHistoryWording: Sendable {
    /// The filter value that shows every kind.
    public let all: String
    public let today: String
    public let yesterday: String

    public init(all: String, today: String, yesterday: String) {
        self.all = all
        self.today = today
        self.yesterday = yesterday
    }
}

/// The engine's activity history: paging, refresh, kind filter and grouping by day.
@MainActor
@Observable
public final class ActivityHistoryModel {
    public static let refreshSeconds = 30

    private let engine: any EngineClient
    private let kindOrder: [String]
    private let wording: ActivityHistoryWording
    private var window: ActivityWindow?

    public private(set) var rows: [ActivityHistoryRow]?
    public private(set) var unreadable: [String] = []
    public private(set) var totals: [ActivityHistoryTotal] = []
    public private(set) var more = false
    public private(set) var busy = false
    public private(set) var error: String?
    public var filter: String

    /// `kindOrder` lists the row kinds the filter offers, in the order it offers them.
    public init(engine: any EngineClient, kindOrder: [String], wording: ActivityHistoryWording) {
        self.engine = engine
        self.kindOrder = kindOrder
        self.wording = wording
        self.filter = wording.all
    }

    public var kinds: [String] {
        let present = Set((rows ?? []).map(\.kind))
        return kindOrder.filter { present.contains($0) }
    }

    public var currentFilter: String { kinds.contains(filter) ? filter : wording.all }

    public var listState: ActivityListState {
        guard let rows else { return error == nil ? .loading : .unread }
        if rows.isEmpty { return .empty }
        return visibleRows.isEmpty ? .filteredOut : .listed
    }

    /// Totals count every kind, so they show only when no kind is filtered out.
    public var visibleTotals: [ActivityHistoryTotal] { currentFilter == wording.all ? totals : [] }

    public var visibleRows: [ActivityHistoryRow] {
        let current = currentFilter
        return (rows ?? []).filter { current == wording.all || $0.kind == current }
    }

    public var groups: [ActivityDayGroup] {
        let now = Date()
        var out: [(label: String, rows: [ActivityHistoryRow])] = []
        for row in visibleRows {
            let label = ActivityClock.dayLabel(
                at: row.at, now: now, today: wording.today, yesterday: wording.yesterday)
            if let last = out.last, last.label == label {
                out[out.count - 1].rows.append(row)
            } else {
                out.append((label, [row]))
            }
        }
        return out.map { ActivityDayGroup(label: $0.label, rows: $0.rows) }
    }

    public func load() async {
        await refresh()
    }

    public func run(loadFirst: Bool) async {
        if loadFirst { await refresh() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Self.refreshSeconds))
            if Task.isCancelled { break }
            await refresh()
        }
    }

    public func refresh() async { await read(older: false) }
    public func loadOlder() async {
        guard more else { return }
        await read(older: true)
    }

    private func read(older: Bool) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let next = try await ActivityWindow.read(previous: window, older: older) { limit, cursor in
                try await self.engine.call(
                    "activity_page", ActivityPageParams(limit: limit, cursor: cursor),
                    as: ActivityWindow.Reply.self, timeout: .seconds(30)
                )
            }
            try Task.checkCancellation()
            window = next
            rows = next.rows
            totals = next.totals
            unreadable = next.unreadable
            more = next.hasMore
            error = nil
        } catch is CancellationError {
            return
        } catch {
            self.error = EngineWire.describe(error)
        }
    }
}

/// Times of history rows: the day heading, the clock time and a UTC stamp.
@MainActor
public enum ActivityClock {
    private static let dateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.setLocalizedDateFormatFromTemplate("EEEMMMdy")
        return formatter
    }()

    private static let clockFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.timeStyle = .short
        formatter.dateStyle = .none
        return formatter
    }()

    public static func dayLabel(at seconds: Int64, now: Date, today: String, yesterday: String) -> String {
        let calendar = Calendar.current
        let date = Date(timeIntervalSince1970: Double(seconds))
        let day = calendar.startOfDay(for: date)
        let start = calendar.startOfDay(for: now)
        if day == start { return today }
        if let previous = calendar.date(byAdding: .day, value: -1, to: start), day == previous {
            return yesterday
        }
        return dateFormatter.string(from: date)
    }

    public static func clock(at seconds: Int64) -> String {
        clockFormatter.string(from: Date(timeIntervalSince1970: Double(seconds)))
    }

    /// `yyyy-MM-dd HH:mm` in UTC. The host appends the zone's name.
    public nonisolated static func utcMinute(at seconds: Int64) -> String {
        let text = ISO8601DateFormatter().string(from: Date(timeIntervalSince1970: Double(seconds)))
        return String(text.prefix(16)).replacingOccurrences(of: "T", with: " ")
    }
}
