import Foundation

// What the storage page shows, offers and toggles, as typed values. The caller words them.

/// A notice a drive's health panel shows above its readings.
public enum StorageDriveNotice: Equatable, Sendable {
    /// The volume was not matched to a physical drive.
    case unmatched
    /// The tool that reads drive health is not installed. Shown whatever the drive's status.
    case toolMissing
    /// The connection does not pass health through; when the last good reading was taken, if there is one.
    case unavailable(lastAt: Double?)
    case needsAdministrator
}

extension StorageDriveCard {
    /// The panel's notices, in the order they are shown.
    public func notices(toolAvailable: Bool, onWindows: Bool) -> [StorageDriveNotice] {
        var list: [StorageDriveNotice] = []
        if state(toolAvailable: toolAvailable) == .unmatched {
            list.append(.unmatched)
        } else if !toolAvailable {
            list.append(.toolMissing)
        }
        if isUnavailable { list.append(.unavailable(lastAt: latest?.at)) }
        if latest?.needsAdministrator(onWindows: onWindows) == true { list.append(.needsAdministrator) }
        return list
    }

    /// This drive's alerts, in the report's order and at most `limit` of them.
    public func recentAlerts(in alerts: [StorageHealthAlert], limit: Int) -> [StorageHealthAlert] {
        Array(alerts.filter { $0.disk == disk }.prefix(limit))
    }
}

extension StorageTrend {
    /// One point draws no line.
    public var hasLine: Bool { positions.count > 1 }

    /// The first and last readings were taken at different times, so both dates are worth naming.
    public var spansTime: Bool { first.at != last.at }
}

/// A list cut to `limit` items until it is opened.
public struct StorageCollapsedList<Element> {
    public let shown: [Element]
    /// How many items opening the list adds.
    public let extra: Int
    /// The list is long enough to be opened and closed.
    public var collapsible: Bool { extra > 0 }

    public init(_ all: [Element], limit: Int, showAll: Bool) {
        shown = showAll ? all : Array(all.prefix(limit))
        extra = max(0, all.count - limit)
    }
}

/// Why a folder's list has no rows to show, or is not there yet.
public enum StorageFolderState: Equatable, Sendable {
    case loading
    case scanning(seconds: Int)
    case empty(searching: Bool)
    case noneMatchFilters

    public static func current(
        hasFolder: Bool, opening: Bool, scanning: Bool, seconds: Int, busy: Bool, searching: Bool,
        listed: Int, shown: Int
    ) -> [StorageFolderState] {
        var states: [StorageFolderState] = []
        if !hasFolder {
            if opening {
                states.append(.loading)
            } else if scanning {
                states.append(.scanning(seconds: seconds))
            }
        }
        if hasFolder && listed == 0 && !busy && !scanning { states.append(.empty(searching: searching)) }
        if listed > 0 && shown == 0 { states.append(.noneMatchFilters) }
        return states
    }
}

/// How fresh the shown sizes are.
public enum StorageScanState: Equatable, Sendable {
    /// Sizes from `since` are shown while a new scan runs.
    case refreshing(since: Double)
    case scanning(seconds: Int)
    /// `saved` marks sizes read back from the last saved scan.
    case updated(at: Double, saved: Bool)
    case unscanned

    public init(folder: StorageFolder?, scanning: Bool, seconds: Int) {
        if let folder, scanning {
            self = .refreshing(since: folder.scanned_at)
        } else if scanning {
            self = .scanning(seconds: seconds)
        } else if let folder {
            self = .updated(at: folder.scanned_at, saved: folder.from_snapshot == true)
        } else {
            self = .unscanned
        }
    }
}

/// What the findings have to offer at a glance.
public enum StorageHeadline: Equatable, Sendable {
    /// No report is read yet.
    case looking
    case eligible(bytes: Int64)
    case nothing

    public init(hasReport: Bool, freeable: Int64) {
        self = !hasReport ? .looking : freeable > 0 ? .eligible(bytes: freeable) : .nothing
    }
}

extension StorageModel {
    public var scanState: StorageScanState {
        StorageScanState(folder: folder, scanning: scanning, seconds: scanSeconds)
    }

    public var headlineState: StorageHeadline { StorageHeadline(hasReport: report != nil, freeable: freeable) }

    /// Clearing in bulk is offered above one safe item; a single one is cleared from its row.
    public var offersClearSafe: Bool { safeItems.count > 1 }

    public func folderStates(_ listing: Listing) -> [StorageFolderState] {
        StorageFolderState.current(
            hasFolder: folder != nil, opening: opening, scanning: scanning, seconds: scanSeconds, busy: busy,
            searching: results != nil, listed: listing.allRows.count, shown: listing.rows.count)
    }

    /// Opens or closes a filter's choices. Only one menu is open at a time.
    public func toggleFilterMenu(_ menu: FilterMenu) {
        volumeMenu = false
        filterMenu = filterMenu == menu ? nil : menu
    }

    /// Opens or closes the volume choices. Only one menu is open at a time.
    public func toggleVolumeMenu() {
        filterMenu = nil
        volumeMenu.toggle()
    }
}
