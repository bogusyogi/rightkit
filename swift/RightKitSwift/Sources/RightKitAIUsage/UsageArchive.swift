import Foundation
import RightKitSystem

/// The last good reading of each source, kept across launches, and its back-off. The coding keys are a saved format.
public struct UsageArchive: Sendable {
    private struct Entry: Codable {
        let id: String
        let displayName: String
        let glyph: String
        let fidelity: UsageFidelity
        let windows: [UsageLimitWindow]
        let fetchedAt: Date
        let headlineID: String?
        let weeklyID: String?
        let tokenUsage: CodexTokenUsage?
        let plan: String?
    }

    private let store: RightKitReadingArchive<Entry>
    private let isKnownGlyph: @Sendable (String) -> Bool
    private let isCodex: @Sendable (String) -> Bool

    /// `primaryID` keeps the bare `backoffKey`. An entry whose mark `isKnownGlyph` refuses is dropped, and so
    /// are the windows of an old Codex reading that Codex no longer reports.
    public init(defaults: UserDefaults, key: String, backoffKey: String, primaryID: String,
                isKnownGlyph: @escaping @Sendable (String) -> Bool,
                isCodex: @escaping @Sendable (String) -> Bool) {
        store = RightKitReadingArchive(defaults: defaults, key: key, backoffKey: backoffKey, primarySource: primaryID)
        self.isKnownGlyph = isKnownGlyph
        self.isCodex = isCodex
    }

    func loadBackoffUntil(providerID: String) -> Date? {
        store.backoffUntil(providerID)
    }

    func saveBackoffUntil(_ date: Date?, providerID: String) {
        store.setBackoffUntil(date, source: providerID)
    }

    public func load() -> [String: (snapshot: UsageSnapshot, fetchedAt: Date)] {
        let entries = store.load().filter { isKnownGlyph($0.glyph) }

        var result: [String: (snapshot: UsageSnapshot, fetchedAt: Date)] = [:]
        for entry in entries {
            let windows: [UsageLimitWindow]
            if isCodex(entry.id) {
                windows = entry.windows.filter { Self.isLiveCodexWindow($0.id) }
                if windows.isEmpty { continue }
            } else {
                windows = entry.windows
            }
            var snapshot = UsageSnapshot(
                id: entry.id,
                displayName: entry.displayName,
                glyphName: entry.glyph,
                fidelity: entry.fidelity,
                status: .stale(since: entry.fetchedAt),
                windows: windows,
                headlineID: entry.headlineID,
                weeklyID: entry.weeklyID,
                tokenUsage: entry.tokenUsage
            )
            snapshot.plan = entry.plan
            result[entry.id] = (snapshot, entry.fetchedAt)
        }
        return result
    }

    /// A kept reading as it is shown before its source answers again.
    static func stale(_ item: (snapshot: UsageSnapshot, fetchedAt: Date)) -> UsageSnapshot {
        var snapshot = item.snapshot
        snapshot.status = .stale(since: item.fetchedAt)
        snapshot.readAt = item.fetchedAt
        return snapshot
    }

    /// What `load` gave, as a launch shows it: by id, the disconnected left out, a source named as the person
    /// named it.
    public static func readings(
        _ loaded: [String: (snapshot: UsageSnapshot, fetchedAt: Date)], without disconnected: Set<String>,
        nicknames: [String: String]
    ) -> [UsageSnapshot] {
        loaded.keys.sorted().compactMap { id in
            guard !disconnected.contains(id), let item = loaded[id] else { return nil }
            var snapshot = stale(item)
            if let name = nicknames[id] { snapshot.displayName = name }
            return snapshot
        }
    }

    private static func isLiveCodexWindow(_ id: String) -> Bool {
        id == "primary" || id == "secondary"
            || id.hasPrefix("spark")
            || id.hasPrefix("code-review")
    }

    func save(_ readings: [String: (snapshot: UsageSnapshot, fetchedAt: Date)]) {
        let entries = readings.values.map {
            Entry(
                id: $0.snapshot.id,
                displayName: $0.snapshot.displayName,
                glyph: $0.snapshot.glyphName,
                fidelity: $0.snapshot.fidelity,
                windows: $0.snapshot.windows,
                fetchedAt: $0.fetchedAt,
                headlineID: $0.snapshot.headlineID,
                weeklyID: $0.snapshot.weeklyID,
                tokenUsage: $0.snapshot.tokenUsage,
                plan: $0.snapshot.plan
            )
        }
        store.save(entries)
    }

    func forget(_ providerID: String) {
        var readings = load()
        readings.removeValue(forKey: providerID)
        save(readings)
    }
}
