import Foundation

/// The rows shown for a folder or a search, with the counts and the scales the list is drawn against.
public struct StorageListing: Sendable {
    public var allRows: [StorageRow] = []
    public var rows: [StorageRow] = []
    public var undated = 0
    public var filtersOn = false
    public var total: Int64 = 1
    public var largest: Int64 = 1

    public init() {}
}

/// Builds the listing from the rows in view and the active filters. Pure: the caller supplies the rows,
/// whether a search is showing, the effective date filter and the clock.
/// - `searching` is true when the rows come from a search rather than the open folder.
/// - `changed` is the date filter that applies (already reduced to `.any` when the folder has no dates).
public func storageListing(
    allRows: [StorageRow],
    searching: Bool,
    searchUndated: Int,
    kind: StorageKindFilter,
    minSize: Int64,
    changed: StorageChangedFilter,
    now: Double
) -> StorageListing {
    var out = StorageListing()
    out.allRows = allRows
    out.filtersOn = kind != .all || minSize > 0 || changed != .any
    let listRange = searching ? nil : changed.range(now: now)
    var listUndated = 0
    if out.filtersOn {
        let kept = storageFilterRows(out.allRows, kind: kind, minSize: minSize, range: listRange)
        out.rows = kept.rows
        listUndated = kept.undated
    } else {
        out.rows = out.allRows
    }
    out.undated = changed == .any ? 0 : (searching ? searchUndated : listUndated)
    out.largest = max(1, out.rows.map(\.bytes).max() ?? 1)
    out.total = max(1, out.allRows.reduce(0) { $0 + $1.bytes })
    return out
}

/// The media types the compress action accepts.
public let storageCompressExtensions: Set<String> = ["jpg", "jpeg", "png", "mp4", "m4v", "mov"]

/// True when the row is a file the compress action can take, and the action is switched on.
public func storageCanCompress(_ row: StorageRow, enabled: Bool) -> Bool {
    guard enabled, !row.is_dir else { return false }
    return storageCompressExtensions.contains((row.path as NSString).pathExtension.lowercased())
}

/// The mount a folder under `root` belongs to: its external volume, else the internal one, else "/".
public func storageMountForFolder(root: String?, volumes: [StorageVolume]) -> String {
    volumes.first { !$0.isInternal && $0.mount_point == root }?.mount_point
        ?? volumes.first { $0.isInternal }?.mount_point
        ?? "/"
}
