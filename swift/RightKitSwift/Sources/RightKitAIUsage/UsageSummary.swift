import Foundation

/// Where one service's usage stands, as far as one line can say. The host words it.
public enum UsageSummary: Equatable, Sendable {
    public struct Reading: Equatable, Sendable {
        public let label: String
        public let percent: Int

        public init(label: String, percent: Int) {
            self.label = label
            self.percent = percent
        }
    }

    case notConnected
    case current([Reading])
    /// The source has not answered since `since`; these are what it said then.
    case stale(since: Date, [Reading])
    case unreadable

    /// Reads the first usage source whose id begins with `prefix`, from the first three of its windows
    /// that belong to no group, leaving out any with no reading.
    public init(of snapshots: [UsageSnapshot], prefix: String) {
        guard let snapshot = snapshots.first(where: { $0.kind == .usage && $0.id.hasPrefix(prefix) }) else {
            self = .notConnected
            return
        }
        let readings = snapshot.windows.filter { $0.group == nil }.prefix(3).compactMap { window in
            window.usedFraction.map { Reading(label: window.label, percent: Int(($0 * 100).rounded())) }
        }
        if case .ok = snapshot.status {
            self = .current(readings)
        } else if let since = snapshot.status.staleSince {
            self = .stale(since: since, readings)
        } else {
            self = .unreadable
        }
    }
}
