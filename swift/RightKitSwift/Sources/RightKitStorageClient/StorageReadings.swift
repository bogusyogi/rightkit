import Foundation

// What the storage views show, as typed values. The caller words them.

/// What keeps an ineligible finding where it is, read from the engine's text about it.
public enum StorageNoteCause: Equatable, Sendable {
    /// It needs a command typed in a terminal.
    case command
    case running
    case other
}

public extension StorageFinding {
    var noteCause: StorageNoteCause {
        let text = "\(action) \(reason)".lowercased()
        if text.contains("xcrun") || text.contains("terminal") || text.contains("command") { return .command }
        if text.contains("in use") || text.contains("running") { return .running }
        return .other
    }
}

/// How the leftover Chrome copies count towards the space that can be freed.
public enum StorageSnapshotGain: Equatable, Sendable {
    case unknown, none
    case bytes(Int64)

    init(known: Bool, bytes: Int64) {
        self = !known ? .unknown : bytes == 0 ? .none : .bytes(bytes)
    }
}

func storageSnapshotChange(_ count: Int, since before: Int?, dated: Bool) -> Int? {
    guard dated, let before, count != before else { return nil }
    return count - before
}

public extension StorageChromeSnapshots {
    /// How the count moved since the last one, or nil when it did not or there was none.
    var change: Int? { storageSnapshotChange(count, since: since_count, dated: since_at != nil) }
    var gain: StorageSnapshotGain { StorageSnapshotGain(known: reclaimable_known, bytes: reclaimable_bytes) }
}

public extension CleanupAPI.ChromeSnapshots {
    /// How the count moved since the last one, or nil when it did not or there was none.
    var change: Int? { storageSnapshotChange(count, since: sinceCount, dated: sinceAt != nil) }
    var gain: StorageSnapshotGain { StorageSnapshotGain(known: reclaimableKnown, bytes: reclaimableBytes) }
}

/// What is known about the health of the drive behind a volume.
public enum StorageDriveState: Equatable, Sendable {
    /// The volume was not matched to a physical drive.
    case unmatched
    case unread
    /// Nothing is read yet because the tool that reads drive health is not installed.
    case toolMissing
    /// The connection does not pass health through; the last good reading, if there is one.
    case unavailable(last: StorageHealthReading?)
    case read(StorageHealthReading, warning: Bool)
    case noReading
}

public extension StorageDriveCard {
    var isUnavailable: Bool { status == "unavailable" }

    /// `toolAvailable` is the health report's `tool_available`.
    func state(toolAvailable: Bool) -> StorageDriveState {
        if disk == nil { return .unmatched }
        if status == "unknown" { return toolAvailable ? .unread : .toolMissing }
        if isUnavailable { return .unavailable(last: latest) }
        return latest.map { .read($0, warning: status == "warning") } ?? .noReading
    }
}

public extension StorageHealthReading {
    /// True when the drive answered but gave none of its measurements.
    var hasNoMetrics: Bool {
        temperature_c == nil && wear_percent == nil && written_bytes == nil && power_on_hours == nil && media_errors == nil
    }

    /// On Windows a drive gives no measurements to a process without administrator rights.
    func needsAdministrator(onWindows: Bool) -> Bool { onWindows && hasNoMetrics }
}

/// The range of a metric over time, with where each point falls between the first and the last.
public struct StorageTrend: Sendable {
    public let first: (at: Double, value: Double)
    public let last: (at: Double, value: Double)
    public let low: Double
    public let high: Double
    /// The top of the axis; a flat line still gets one.
    public let top: Double
    /// From 0 to 1, by time.
    public let positions: [Double]

    public init?(_ points: [(at: Double, value: Double)]) {
        guard let first = points.first, let last = points.last else { return nil }
        self.first = first
        self.last = last
        low = points.map(\.value).min() ?? 0
        high = points.map(\.value).max() ?? 0
        top = high > low ? high : low + 1
        positions = points.map { ($0.at - first.at) / max(last.at - first.at, 1) }
    }
}

/// The whole percent a part takes of a total, or nil when it is under one percent.
public func storageSharePercent(_ bytes: Int64, of total: Int64) -> Int? {
    let percent = Double(bytes) / Double(total) * 100
    return percent >= 1 && percent.isFinite ? Int(percent.rounded()) : nil
}

public extension StorageInspect {
    /// The allocated size minus the file's own length, when it is known and at least `minimum` either way.
    func overhead(allocated: Int64, minimum: Int64) -> Int64? {
        logical_bytes.map { allocated - $0 }.flatMap { abs($0) >= minimum ? $0 : nil }
    }
}

public extension StorageListing {
    /// The largest rows that take up space, for a strip drawn by size.
    func stripRows(limit: Int) -> [StorageRow] { Array(rows.filter { $0.bytes > 0 }.prefix(limit)) }
}

public extension StorageVolume {
    /// The used share of the volume, or nil when its capacity is unknown.
    var usedFraction: Double? {
        guard let total_bytes, let available_bytes, total_bytes > 0 else { return nil }
        return 1 - Double(available_bytes) / Double(total_bytes)
    }

    var canChoose: Bool { !isNetwork || isResponding }
}

public extension StorageModel.PendingTrash {
    var bytes: Int64 { items.reduce(Int64(0)) { $0 + $1.bytes } }
    var partial: Bool { items.contains { $0.partial } }
}

extension StorageModel {
    /// Why the page shows no live scan.
    public enum ScanNotice: Equatable, Sendable {
        case scanOff
        case networkVolume(responding: Bool)
    }

    /// What is missing from the sizes of the open folder.
    public enum FolderNotice: Hashable, Sendable {
        case accessMissing
        case incomplete(unread: Int)
        case limited
    }

    public enum PreviewState: Sendable {
        /// Files on network drives are not read for a preview.
        case network
        case phase(Preview.Phase)
    }

    public enum ChangesState: Sendable {
        case otherVolume
        case noChanges
        /// There is no earlier scan to compare with; the engine's reason, if it gave one.
        case noComparison(String?)
        case changes([StorageChange])
    }

    public var activeDrive: StorageDriveCard? { health?.drives.first { $0.mount == active } }

    public var canRescan: Bool { scanOn && !(busy || scanning || activeVolume?.state == "not responding") }

    /// The volumes to choose from, network volumes last.
    public var orderedVolumes: [StorageVolume] {
        volumeList.filter { !$0.isNetwork } + volumeList.filter { $0.isNetwork }
    }

    public var scanNotice: ScanNotice? {
        if !scanOn { return .scanOff }
        guard let volume = activeVolume, volume.isNetwork, !scanning, folder == nil else { return nil }
        return .networkVolume(responding: volume.isResponding)
    }

    public var folderNotices: [FolderNotice] {
        guard let folder, results == nil else { return [] }
        var list: [FolderNotice] = []
        let needsAccess = folder.needs_access == true
        let accessMissing = needsAccess && access != nil && access != "granted"
        if accessMissing { list.append(.accessMissing) }
        if folder.incomplete == true && !accessMissing { list.append(.incomplete(unread: folder.unread ?? 0)) }
        if !needsAccess && folder.limited == true { list.append(.limited) }
        return list
    }

    public func selectedRow(in listing: Listing) -> StorageRow? {
        selected.flatMap { path in listing.allRows.first { $0.path == path } }
    }

    /// The inspection of this row, or nil while it is read.
    public func inspection(of row: StorageRow) -> Inspection? {
        inspect.flatMap { $0.path == row.path ? $0 : nil }
    }

    /// The listed date of a row, used until the row has been inspected.
    public func listedDate(of row: StorageRow) -> Double? {
        guard inspection(of: row) == nil, let modified = row.modified, modified != 0 else { return nil }
        return modified
    }

    /// The preview of this row, or nil when its kind has none.
    public func previewState(of row: StorageRow) -> PreviewState? {
        guard isPreviewable(row) else { return nil }
        if onNetwork(row.path) { return .network }
        return .phase(preview.flatMap { $0.path == row.path ? $0.phase : nil } ?? .reading)
    }

    public var canPlanMove: Bool {
        !busy && moveDraft?.destination.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
    }

    public var changesState: ChangesState {
        if !internalActive { return .otherVolume }
        guard let growth, growth.available else { return .noComparison(growth?.reason) }
        let changes = growth.grown + growth.shrunk
        return changes.isEmpty ? .noChanges : .changes(changes)
    }
}

public extension StorageDuplicatesModel.Pending {
    var bytes: Int64 { items.reduce(Int64(0)) { $0 + $1.bytes } }
}

extension StorageDuplicatesModel {
    public var canFind: Bool { !busy && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}
