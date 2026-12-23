import Foundation
import RightKitEngineClient

/// The list and detail rules of the apps section: filtering, sorting, leftover selection, totals.
/// Pure functions over the wire types; the caller keeps the state and the wording.
public enum AppsRules {
    public static let day: Int64 = 86_400
    public static let unusedDays: Int64 = 90

    public static func now() -> Int64 { Int64(Date().timeIntervalSince1970) }

    /// Whole days from an epoch time to now, as the last-used text counts them.
    public static func daysSince(_ epoch: Int64) -> Int {
        Int((now() - epoch) / day)
    }

    /// True when an engine answer is stamped at or after the moment the request began.
    public static func answered(at stamp: Int64?, since began: Int64) -> Bool {
        stamp.map { $0 >= began } ?? false
    }

    /// Replaces the row with the same path, or appends it when the app is new to the list.
    public static func upsert(_ row: AppsAPI.Entry, into apps: inout [AppsAPI.Entry]) {
        if let index = apps.firstIndex(where: { $0.path == row.path }) {
            apps[index] = row
        } else {
            apps.append(row)
        }
    }

    public static func byPath(_ rows: [AppsAPI.Update]) -> [String: AppsAPI.Update] {
        var out: [String: AppsAPI.Update] = [:]
        for row in rows { out[row.path] = row }
        return out
    }

    public static func shown(
        apps: [AppsAPI.Entry],
        updates: [String: AppsAPI.Update],
        query: String,
        filter: AppsFilter,
        now: Int64
    ) -> [AppsAPI.Entry] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return apps
            .filter { app in
                let matches = needle.isEmpty
                    || app.name.lowercased().contains(needle)
                    || (app.bundleId ?? "").lowercased().contains(needle)
                let unused = filter != .unused
                    || (app.lastUsed.map { now - $0 >= unusedDays * day } ?? false)
                let withUpdate = filter != .updates || updates[app.path]?.state == "available"
                return matches && unused && withUpdate
            }
            .sorted { ($1.sizeBytes, $0.path) < ($0.sizeBytes, $1.path) }
    }

    public static func updateCount(apps: [AppsAPI.Entry], updates: [String: AppsAPI.Update]) -> Int {
        apps.filter { updates[$0.path]?.state == "available" }.count
    }

    public static func isFiltered(query: String, filter: AppsFilter) -> Bool {
        !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || filter != .all
    }

    /// The detail rows with the app's own bundle row first when the engine did not list it.
    public static func merged(items: [AppsAPI.Related], bundle: AppsAPI.Related, appPath: String) -> [AppsAPI.Related] {
        var next = items
        if !next.contains(where: { $0.path == appPath }) {
            next.insert(bundle, at: 0)
        }
        return next
    }

    /// The app's own bundle row. The caller passes the label, location and reason wording.
    public static func bundleRow(
        _ app: AppsAPI.Entry,
        label: String,
        location: String,
        reason: String
    ) -> AppsAPI.Related {
        AppsAPI.Related(
            path: app.path,
            label: label,
            location: location,
            exact: true,
            confidence: "exact",
            reason: reason,
            admin: false,
            sizeBytes: app.sizeBytes,
            preselected: app.protectedReason == nil
        )
    }

    /// The paths picked before the engine answers: the bundle, unless the app is protected.
    public static func initialPicks(_ app: AppsAPI.Entry) -> Set<String> {
        app.protectedReason == nil ? [app.path] : []
    }

    public static func uniqueBackground(_ rows: [AppsAPI.Background]) -> [AppsAPI.Background] {
        var seen = Set<String>()
        return rows.filter { seen.insert("\($0.kind):\($0.label)").inserted }
    }

    public static func uniqueReceipts(_ rows: [String]) -> [String] {
        var known = Set<String>()
        return rows.filter { known.insert($0).inserted }
    }

    /// The rows that are shown: receipts that sit inside a library or the app itself are hidden.
    public static func visible(items: [AppsAPI.Related], appPath: String) -> [AppsAPI.Related] {
        let taken =
            [appPath]
            + items.filter { $0.location == "User Library" || $0.location == "System Library" }.map(\.path)
        return items.filter { item in
            item.location != "Installer receipt"
                || !taken.contains { item.path == $0 || item.path.hasPrefix("\($0)/") }
        }
    }

    public static func totalBytes(_ rows: [AppsAPI.Related]) -> Int64 {
        rows.reduce(0) { $0 + $1.sizeBytes }
    }

    public static func adminCount(_ rows: [AppsAPI.Related]) -> Int {
        rows.filter(\.admin).count
    }
}
