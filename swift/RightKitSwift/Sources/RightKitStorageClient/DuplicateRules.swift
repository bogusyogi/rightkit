import Foundation

/// The duplicate finder's rules: which groups are still open after copies are moved, and what they free.
/// Pure functions over the wire types; the caller keeps the state and the wording.
public enum StorageDuplicateRules {
    /// The groups still to show: each group's extras less the copies already moved. Empty groups are dropped.
    public static func remaining(_ report: StorageDuplicateReport?, removed: Set<String>) -> [StorageDuplicateGroup] {
        (report?.groups ?? []).compactMap { group in
            let extras = group.extras.filter { !removed.contains($0) }
            return extras.isEmpty ? nil : StorageDuplicateGroup(kept_path: group.kept_path, extras: extras, size_bytes: group.size_bytes)
        }
    }

    /// How many copies could go.
    public static func extraCount(_ groups: [StorageDuplicateGroup]) -> Int {
        groups.reduce(0) { $0 + $1.extras.count }
    }

    /// The bytes that moving the extras of these groups would free.
    public static func reclaimable(_ groups: [StorageDuplicateGroup]) -> Int64 {
        groups.reduce(Int64(0)) { $0 + Int64($1.extras.count) * $1.size_bytes }
    }
}
