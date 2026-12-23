import Foundation

// Wire types for the storage browser: volumes, folders, scans, search, inspection, moves,
// cleanup findings, drive health and duplicate groups. Only access
// modifiers and initialisers were added.

public struct StorageVolume: Codable, Sendable, Equatable, Identifiable {
    public let name: String
    public let mount_point: String
    public let total_bytes: Int64?
    public let available_bytes: Int64?
    public let reclaimable_bytes: Int64?
    public let removable: Bool?
    public let isInternal: Bool
    public let disk_image: Bool
    public let kind: String
    public let detail: String?
    public let state: String

    public var id: String { mount_point }
    public var isNetwork: Bool { kind == "network" }
    public var isResponding: Bool { state == "ok" }

    public init(
        name: String, mount_point: String, total_bytes: Int64?, available_bytes: Int64?, reclaimable_bytes: Int64?,
        removable: Bool?, isInternal: Bool, disk_image: Bool, kind: String, detail: String?, state: String
    ) {
        self.name = name
        self.mount_point = mount_point
        self.total_bytes = total_bytes
        self.available_bytes = available_bytes
        self.reclaimable_bytes = reclaimable_bytes
        self.removable = removable
        self.isInternal = isInternal
        self.disk_image = disk_image
        self.kind = kind
        self.detail = detail
        self.state = state
    }

    enum CodingKeys: String, CodingKey {
        case name, mount_point, total_bytes, available_bytes, reclaimable_bytes, removable
        case isInternal = "internal"
        case disk_image, kind, detail, state
    }
}

public struct StorageRow: Codable, Sendable, Equatable, Identifiable {
    public let path: String
    public let name: String
    public let is_dir: Bool
    public let bytes: Int64
    public let summary: Bool?
    public let modified: Double?

    public var id: String { path }
    public var isActionable: Bool { summary != true }

    public init(path: String, name: String, is_dir: Bool, bytes: Int64, summary: Bool?, modified: Double?) {
        self.path = path
        self.name = name
        self.is_dir = is_dir
        self.bytes = bytes
        self.summary = summary
        self.modified = modified
    }
}

public struct StorageFolder: Codable, Sendable, Equatable {
    public var path: String
    public var root: String
    public var rows: [StorageRow]
    public var total_children: Int?
    public var incomplete: Bool?
    public var needs_access: Bool?
    public var unread: Int?
    public var limited: Bool?
    public var root_label: String
    public var scanned_at: Double
    public var from_snapshot: Bool?
    public var has_dates: Bool?

    public init(
        path: String, root: String, rows: [StorageRow], total_children: Int?, incomplete: Bool?, needs_access: Bool?,
        unread: Int?, limited: Bool?, root_label: String, scanned_at: Double, from_snapshot: Bool?, has_dates: Bool?
    ) {
        self.path = path
        self.root = root
        self.rows = rows
        self.total_children = total_children
        self.incomplete = incomplete
        self.needs_access = needs_access
        self.unread = unread
        self.limited = limited
        self.root_label = root_label
        self.scanned_at = scanned_at
        self.from_snapshot = from_snapshot
        self.has_dates = has_dates
    }
}

public struct StorageScanStatus: Codable, Sendable, Equatable {
    public let running: Bool
    public let running_root: String?
    public let has_index: Bool?
    public let root: String?
    public let scanned_at: Double?
    public let from_snapshot: Bool?
    public let live_refresh: Bool?

    public init(
        running: Bool, running_root: String?, has_index: Bool?, root: String?, scanned_at: Double?,
        from_snapshot: Bool?, live_refresh: Bool?
    ) {
        self.running = running
        self.running_root = running_root
        self.has_index = has_index
        self.root = root
        self.scanned_at = scanned_at
        self.from_snapshot = from_snapshot
        self.live_refresh = live_refresh
    }
}

public struct StorageChange: Codable, Sendable, Equatable {
    public let path: String
    public let bytes: Int64

    public init(path: String, bytes: Int64) {
        self.path = path
        self.bytes = bytes
    }
}

public struct StorageGrowth: Codable, Sendable, Equatable {
    public let available: Bool
    public let since: Double?
    public let grown: [StorageChange]
    public let shrunk: [StorageChange]
    public let reason: String?

    public init(available: Bool, since: Double?, grown: [StorageChange], shrunk: [StorageChange], reason: String?) {
        self.available = available
        self.since = since
        self.grown = grown
        self.shrunk = shrunk
        self.reason = reason
    }
}

public struct StorageChangedRange: Codable, Sendable, Equatable {
    public var since: Double?
    public var before: Double?

    public init(since: Double? = nil, before: Double? = nil) {
        self.since = since
        self.before = before
    }
}

public struct StorageSearchResult: Codable, Sendable, Equatable {
    public let rows: [StorageRow]
    public let undated: Int
    public let has_dates: Bool?

    public init(rows: [StorageRow], undated: Int, has_dates: Bool?) {
        self.rows = rows
        self.undated = undated
        self.has_dates = has_dates
    }
}

public struct StorageFileIdentity: Codable, Sendable, Equatable {
    public let dev: UInt64
    public let ino: UInt64
    public let is_dir: Bool

    public init(dev: UInt64, ino: UInt64, is_dir: Bool) {
        self.dev = dev
        self.ino = ino
        self.is_dir = is_dir
    }
}

public struct StorageInspect: Codable, Sendable, Equatable {
    public let is_dir: Bool
    public let is_link: Bool?
    public let logical_bytes: Int64?
    public let created_at: Double?
    public let modified_at: Double?
    public let files: Int?
    public let folders: Int?

    public init(
        is_dir: Bool, is_link: Bool?, logical_bytes: Int64?, created_at: Double?, modified_at: Double?,
        files: Int?, folders: Int?
    ) {
        self.is_dir = is_dir
        self.is_link = is_link
        self.logical_bytes = logical_bytes
        self.created_at = created_at
        self.modified_at = modified_at
        self.files = files
        self.folders = folders
    }
}

public struct StorageMovePlan: Codable, Sendable, Equatable {
    public let target: String
    public let same_volume: Bool

    public init(target: String, same_volume: Bool) {
        self.target = target
        self.same_volume = same_volume
    }
}

public struct StorageMoveResult: Codable, Sendable, Equatable {
    public let target: String
    public let copied: Bool?

    public init(target: String, copied: Bool?) {
        self.target = target
        self.copied = copied
    }
}

public struct StorageSkipped: Codable, Sendable, Equatable {
    public let path: String
    public let reason: String

    public init(path: String, reason: String) {
        self.path = path
        self.reason = reason
    }
}

public struct StorageFinding: Codable, Sendable, Equatable, Identifiable {
    public let id: String
    public let rule_id: String
    public let rule_name: String?
    public let category: String?
    public let name: String
    public let path: String
    public let bytes: Int64
    public let apparent_bytes: Int64?
    public let partial: Bool
    public let risk: String
    public let eligible: Bool
    public let preselected: Bool?
    public let reason: String
    public let action: String
    public let dev: String
    public let ino: String

    public init(
        id: String, rule_id: String, rule_name: String?, category: String?, name: String, path: String, bytes: Int64,
        apparent_bytes: Int64?, partial: Bool, risk: String, eligible: Bool, preselected: Bool?, reason: String,
        action: String, dev: String, ino: String
    ) {
        self.id = id
        self.rule_id = rule_id
        self.rule_name = rule_name
        self.category = category
        self.name = name
        self.path = path
        self.bytes = bytes
        self.apparent_bytes = apparent_bytes
        self.partial = partial
        self.risk = risk
        self.eligible = eligible
        self.preselected = preselected
        self.reason = reason
        self.action = action
        self.dev = dev
        self.ino = ino
    }
}

public struct StorageChromeSnapshots: Codable, Sendable, Equatable {
    public let count: Int
    public let apparent_bytes: Int64
    public let reclaimable_bytes: Int64
    public let reclaimable_known: Bool
    public let running: Bool
    public let since_at: Double?
    public let since_count: Int?

    public init(
        count: Int, apparent_bytes: Int64, reclaimable_bytes: Int64, reclaimable_known: Bool, running: Bool,
        since_at: Double?, since_count: Int?
    ) {
        self.count = count
        self.apparent_bytes = apparent_bytes
        self.reclaimable_bytes = reclaimable_bytes
        self.reclaimable_known = reclaimable_known
        self.running = running
        self.since_at = since_at
        self.since_count = since_count
    }
}

public struct StorageCleanupReport: Codable, Sendable, Equatable {
    public let chrome_snapshots: StorageChromeSnapshots?
    public let findings: [StorageFinding]
    public let safe_bytes: Int64
    public let review_bytes: Int64
    public let scanned_at: Double

    public init(
        chrome_snapshots: StorageChromeSnapshots?, findings: [StorageFinding], safe_bytes: Int64, review_bytes: Int64,
        scanned_at: Double
    ) {
        self.chrome_snapshots = chrome_snapshots
        self.findings = findings
        self.safe_bytes = safe_bytes
        self.review_bytes = review_bytes
        self.scanned_at = scanned_at
    }
}

public struct StorageCleanupApplyResult: Codable, Sendable, Equatable {
    public let moved_items: Int
    public let moved_bytes: Int64
    public let skipped: [StorageSkipped]
    public let activity_id: String?

    public init(moved_items: Int, moved_bytes: Int64, skipped: [StorageSkipped], activity_id: String?) {
        self.moved_items = moved_items
        self.moved_bytes = moved_bytes
        self.skipped = skipped
        self.activity_id = activity_id
    }
}

public struct StorageSelfTest: Codable, Sendable, Equatable {
    public let kind: String
    public let result: String
    public let passed: Bool?
    public let power_on_hours: Int64?

    public init(kind: String, result: String, passed: Bool?, power_on_hours: Int64?) {
        self.kind = kind
        self.result = result
        self.passed = passed
        self.power_on_hours = power_on_hours
    }
}

public struct StorageHealthReading: Codable, Sendable, Equatable {
    public let at: Double
    public let passed: Bool?
    public let temperature_c: Double?
    public let wear_percent: Double?
    public let written_bytes: Int64?
    public let power_on_hours: Int64?
    public let critical_warning: Int64?
    public let media_errors: Int64?
    public let self_tests: [StorageSelfTest]

    public init(
        at: Double, passed: Bool?, temperature_c: Double?, wear_percent: Double?, written_bytes: Int64?,
        power_on_hours: Int64?, critical_warning: Int64?, media_errors: Int64?, self_tests: [StorageSelfTest]
    ) {
        self.at = at
        self.passed = passed
        self.temperature_c = temperature_c
        self.wear_percent = wear_percent
        self.written_bytes = written_bytes
        self.power_on_hours = power_on_hours
        self.critical_warning = critical_warning
        self.media_errors = media_errors
        self.self_tests = self_tests
    }
}

public struct StorageHealthAlert: Codable, Sendable, Equatable, Identifiable {
    public let id: String
    public let at: Double
    public let disk: String
    public let kind: String
    public let message: String

    public init(id: String, at: Double, disk: String, kind: String, message: String) {
        self.id = id
        self.at = at
        self.disk = disk
        self.kind = kind
        self.message = message
    }
}

public struct StorageDriveCard: Codable, Sendable, Equatable {
    public let mount: String
    public let disk: String?
    public let model: String?
    public let status: String
    public let reachable: Bool?
    public let latest: StorageHealthReading?
    public let history: [StorageHealthReading]

    public init(
        mount: String, disk: String?, model: String?, status: String, reachable: Bool?,
        latest: StorageHealthReading?, history: [StorageHealthReading]
    ) {
        self.mount = mount
        self.disk = disk
        self.model = model
        self.status = status
        self.reachable = reachable
        self.latest = latest
        self.history = history
    }
}

public struct StorageHealthReport: Codable, Sendable, Equatable {
    public let tool_available: Bool
    public let sampled_at: Double?
    public let drives: [StorageDriveCard]
    public let alerts: [StorageHealthAlert]

    public init(tool_available: Bool, sampled_at: Double?, drives: [StorageDriveCard], alerts: [StorageHealthAlert]) {
        self.tool_available = tool_available
        self.sampled_at = sampled_at
        self.drives = drives
        self.alerts = alerts
    }
}

public struct StorageDuplicateGroup: Codable, Sendable, Equatable {
    public let kept_path: String
    public let extras: [String]
    public let size_bytes: Int64

    public init(kept_path: String, extras: [String], size_bytes: Int64) {
        self.kept_path = kept_path
        self.extras = extras
        self.size_bytes = size_bytes
    }
}

public struct StorageDuplicateReport: Codable, Sendable, Equatable {
    public let groups: [StorageDuplicateGroup]
    public let skipped: [StorageSkipped]
    public let diagnostics: [String]
    public let truncated: Bool
    public let files_considered: Int
    public let bytes_read: Int64?

    public init(
        groups: [StorageDuplicateGroup], skipped: [StorageSkipped], diagnostics: [String], truncated: Bool,
        files_considered: Int, bytes_read: Int64?
    ) {
        self.groups = groups
        self.skipped = skipped
        self.diagnostics = diagnostics
        self.truncated = truncated
        self.files_considered = files_considered
        self.bytes_read = bytes_read
    }
}

public struct StorageDuplicatesTrashResult: Codable, Sendable, Equatable {
    public struct Moved: Codable, Sendable, Equatable {
        public let path: String
        public let bytes: Int64

        public init(path: String, bytes: Int64) {
            self.path = path
            self.bytes = bytes
        }
    }

    public let moved: [Moved]
    public let skipped: [StorageSkipped]
    public let moved_bytes: Int64

    public init(moved: [Moved], skipped: [StorageSkipped], moved_bytes: Int64) {
        self.moved = moved
        self.skipped = skipped
        self.moved_bytes = moved_bytes
    }
}

public struct StoragePathParams: Encodable, Sendable {
    public let path: String

    public init(path: String) { self.path = path }
}

public struct StorageCompressOutcome: Decodable, Sendable {
    public let output: String
    public let source_bytes: Int64
    public let output_bytes: Int64
    public let saved_bytes: Int64

    public init(output: String, source_bytes: Int64, output_bytes: Int64, saved_bytes: Int64) {
        self.output = output
        self.source_bytes = source_bytes
        self.output_bytes = output_bytes
        self.saved_bytes = saved_bytes
    }
}

public struct StoragePreviewReply: Decodable, Sendable {
    public let base64: String

    public init(base64: String) { self.base64 = base64 }
}

public struct StorageScanParams: Encodable, Sendable {
    public let path: String?

    public init(path: String?) { self.path = path }
}

public struct StorageSearchParams: Encodable, Sendable {
    public let query: String
    public let minBytes: Int64?
    public let changed: StorageChangedRange?

    public init(query: String, minBytes: Int64?, changed: StorageChangedRange?) {
        self.query = query
        self.minBytes = minBytes
        self.changed = changed
    }
}

public struct StorageIdentityParams: Encodable, Sendable {
    public let path: String
    public let dev: UInt64
    public let ino: UInt64

    public init(path: String, dev: UInt64, ino: UInt64) {
        self.path = path
        self.dev = dev
        self.ino = ino
    }
}

public struct StorageMovePlanParams: Encodable, Sendable {
    public let path: String
    public let dev: UInt64
    public let ino: UInt64
    public let destination: String

    public init(path: String, dev: UInt64, ino: UInt64, destination: String) {
        self.path = path
        self.dev = dev
        self.ino = ino
        self.destination = destination
    }
}

public struct StorageMoveParams: Encodable, Sendable {
    public let path: String
    public let dev: UInt64
    public let ino: UInt64
    public let destination: String
    public let copyAcrossVolumes: Bool

    public init(path: String, dev: UInt64, ino: UInt64, destination: String, copyAcrossVolumes: Bool) {
        self.path = path
        self.dev = dev
        self.ino = ino
        self.destination = destination
        self.copyAcrossVolumes = copyAcrossVolumes
    }
}

public struct StorageMountParams: Encodable, Sendable {
    public let mount: String

    public init(mount: String) { self.mount = mount }
}

public struct StorageMountsParams: Encodable, Sendable {
    public let mounts: [String]

    public init(mounts: [String]) { self.mounts = mounts }
}

public struct StorageCleanupItem: Encodable, Sendable {
    public let rule_id: String
    public let path: String
    public let dev: String
    public let ino: String

    public init(rule_id: String, path: String, dev: String, ino: String) {
        self.rule_id = rule_id
        self.path = path
        self.dev = dev
        self.ino = ino
    }
}

public struct StorageCleanupApplyParams: Encodable, Sendable {
    public let items: [StorageCleanupItem]

    public init(items: [StorageCleanupItem]) { self.items = items }
}

public struct StorageIdParams: Encodable, Sendable {
    public let id: String

    public init(id: String) { self.id = id }
}

public struct StorageDuplicateTrashItem: Encodable, Sendable {
    public let kept: String
    public let path: String

    public init(kept: String, path: String) {
        self.kept = kept
        self.path = path
    }
}

public struct StorageDuplicatesTrashParams: Encodable, Sendable {
    public let items: [StorageDuplicateTrashItem]

    public init(items: [StorageDuplicateTrashItem]) { self.items = items }
}
