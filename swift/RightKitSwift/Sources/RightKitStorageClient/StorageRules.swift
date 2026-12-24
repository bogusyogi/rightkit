import Foundation

// Pure rules of the storage browser: path display, file-kind classification, the kind and
// date filters, finding grouping, the folder listing filter, breadcrumbs and network checks.
// Labels, colours and user-facing wording stay with the caller.

/// Display form of a path: a macOS home path shows as `~`. Other paths are returned unchanged.
public func storageShortPath(_ path: String) -> String {
    let prefix = "/Users/"
    guard path.hasPrefix(prefix) else { return path }
    let rest = path.dropFirst(prefix.count)
    if rest.isEmpty { return path }
    guard let slash = rest.firstIndex(of: "/") else { return "~" }
    if slash == rest.startIndex { return path }
    return "~" + rest[slash...]
}

public enum StorageKind: String, CaseIterable, Sendable {
    case apps, downloads, developer, caches, media, documents, appdata, system, mixed

    private static let mediaExtensions: Set<String> = [
        "mov", "mp4", "m4v", "mkv", "avi", "mp3", "m4a", "wav", "flac", "jpg", "jpeg", "png", "heic", "raw",
        "cr2", "dng", "photoslibrary", "musiclibrary", "fcpbundle",
    ]
    private static let developerNames: Set<String> = [
        "node_modules", "target", ".build", "DerivedData", ".git", ".cargo", ".rustup", ".npm", ".pnpm-store",
        ".gradle", ".nvm", "Developer", "Pods", "venv", ".venv", "dist",
    ]

    public static func of(path: String, isDir: Bool) -> StorageKind {
        let name = path.split(separator: "/", omittingEmptySubsequences: true).last.map(String.init) ?? ""
        let rel = storageShortPath(path)
        if rel.contains("/Library/Caches") || rel.contains("/Library/Logs") || name == ".cache" || name == "Caches" {
            return .caches
        }
        if rel.hasPrefix("/Applications") || name.hasSuffix(".app") { return .apps }
        if developerNames.contains(name) || rel.contains("/Library/Developer") || rel.contains("/node_modules/") {
            return .developer
        }
        if rel.hasPrefix("~/Downloads") || rel.hasPrefix("~/.Trash") { return .downloads }
        let ext = name.lastIndex(of: ".").map { String(name[name.index(after: $0)...]).lowercased() } ?? ""
        if mediaExtensions.contains(ext) || ["~/Movies", "~/Music", "~/Pictures"].contains(where: { rel == $0 || rel.hasPrefix($0 + "/") }) {
            return .media
        }
        if ["~/Documents", "~/Desktop"].contains(where: { rel == $0 || rel.hasPrefix($0 + "/") }) { return .documents }
        if rel.hasPrefix("~/Library") { return .appdata }
        if ["/System", "/private", "/usr", "/bin", "/sbin", "/var", "/opt", "/cores", "/Library"]
            .contains(where: { rel == $0 || rel.hasPrefix($0 + "/") }) {
            return .system
        }
        return isDir ? .mixed : .documents
    }
}

public enum StorageKindFilter: String, CaseIterable, Sendable, Hashable {
    case all, folders, documents, images, video, audio, archives, code, apps, other

    private static let fileKinds: [(StorageKindFilter, Set<String>)] = [
        (.apps, ["dmg", "pkg", "exe", "msi"]),
        (.documents, ["pdf", "doc", "docx", "pages", "rtf", "txt", "md", "odt", "xls", "xlsx", "numbers", "csv", "ppt", "pptx", "key", "epub"]),
        (.images, ["jpg", "jpeg", "png", "gif", "heic", "heif", "tif", "tiff", "webp", "svg", "bmp", "raw", "cr2", "dng", "psd"]),
        (.video, ["mov", "mp4", "m4v", "mkv", "avi", "webm", "mpg", "mpeg"]),
        (.audio, ["mp3", "m4a", "wav", "flac", "aac", "aiff", "ogg"]),
        (.archives, ["zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "iso"]),
        (.code, ["js", "jsx", "ts", "tsx", "rs", "swift", "py", "go", "java", "kt", "c", "h", "cpp", "hpp", "cs", "rb", "php", "sh", "json", "yaml", "yml", "toml", "html", "css", "scss", "xml", "sql"]),
    ]

    public static func of(_ row: StorageRow) -> StorageKindFilter {
        if row.is_dir { return row.name.lowercased().hasSuffix(".app") ? .apps : .folders }
        let name = row.name
        var ext = ""
        if let dot = name.lastIndex(of: "."), dot != name.startIndex {
            ext = String(name[name.index(after: dot)...]).lowercased()
        }
        for (kind, extensions) in fileKinds where extensions.contains(ext) { return kind }
        return .other
    }
}

public enum StorageChangedFilter: String, CaseIterable, Sendable, Hashable {
    case any, week, month, year, older

    public func range(now: Double) -> StorageChangedRange? {
        let day: Double = 86_400
        switch self {
        case .any: return nil
        case .week: return StorageChangedRange(since: now - 7 * day, before: nil)
        case .month: return StorageChangedRange(since: now - 30 * day, before: nil)
        case .year: return StorageChangedRange(since: now - 365 * day, before: nil)
        case .older: return StorageChangedRange(since: nil, before: now - 365 * day)
        }
    }
}

/// Rows of a folder listing that pass the kind, size and date filters.
/// `undated` counts the rows dropped only because they have no modified date and a date range is set.
public func storageFilterRows(
    _ allRows: [StorageRow], kind: StorageKindFilter, minSize: Int64, range: StorageChangedRange?
) -> (rows: [StorageRow], undated: Int) {
    var undated = 0
    let rows = allRows.filter { row in
        if row.summary == true || (kind != .all && StorageKindFilter.of(row) != kind) || row.bytes <= minSize {
            return false
        }
        guard let range else { return true }
        let modified = row.modified ?? 0
        if modified == 0 {
            undated += 1
            return false
        }
        if let since = range.since, modified < since { return false }
        if let before = range.before, modified >= before { return false }
        return true
    }
    return (rows, undated)
}

/// Breadcrumb parts from the volume root down to the folder, each with its display name and path.
public func storageCrumbs(for folder: StorageFolder) -> [(name: String, path: String)] {
    var parts: [(name: String, path: String)] = []
    var path = folder.path
    while !path.isEmpty && path.count >= folder.root.count {
        let leaf = path.split(separator: "/").last.map(String.init) ?? path
        parts.insert((name: path == folder.root ? folder.root_label : leaf, path: path), at: 0)
        if path == folder.root { break }
        if let slash = path.lastIndex(of: "/") {
            let parent = String(path[..<slash])
            path = parent.isEmpty ? "/" : parent
        } else {
            break
        }
    }
    return parts
}

/// True when the path is on, or inside, one of the network volumes.
public func storageIsOnNetwork(_ path: String, volumes: [StorageVolume]) -> Bool {
    volumes.contains { volume in
        guard volume.isNetwork else { return false }
        var root = volume.mount_point
        while root.hasSuffix("/") || root.hasSuffix("\\") { root.removeLast() }
        return path == root || path.hasPrefix(root + "/") || path.hasPrefix(root + "\\")
    }
}

/// True for a file whose extension can be previewed as an image.
public func storageIsPreviewable(_ row: StorageRow) -> Bool {
    guard !row.is_dir, let dot = row.path.lastIndex(of: ".") else { return false }
    return storagePreviewExtensions.contains(String(row.path[row.path.index(after: dot)...]).lowercased())
}

public let storagePreviewExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "webp"]

public struct StorageFindingGroup: Identifiable, Sendable {
    public let key: String
    public let label: String
    public var items: [StorageFinding]
    public var bytes: Int64
    public var partial: Bool
    public var risk: String
    public let reason: String
    public let discovered: Bool

    public var id: String { key }

    public init(
        key: String, label: String, items: [StorageFinding], bytes: Int64, partial: Bool, risk: String,
        reason: String, discovered: Bool
    ) {
        self.key = key
        self.label = label
        self.items = items
        self.bytes = bytes
        self.partial = partial
        self.risk = risk
        self.reason = reason
        self.discovered = discovered
    }

    public static func group(_ list: [StorageFinding]) -> [StorageFindingGroup] {
        var order: [String] = []
        var map: [String: StorageFindingGroup] = [:]
        for finding in list {
            if var group = map[finding.rule_id] {
                group.items.append(finding)
                group.bytes += finding.bytes
                group.partial = group.partial || finding.partial
                if finding.risk != "safe" { group.risk = "review" }
                map[finding.rule_id] = group
            } else {
                let label = finding.rule_name ?? finding.name
                let labelOrName = label.isEmpty ? finding.name : label
                order.append(finding.rule_id)
                map[finding.rule_id] = StorageFindingGroup(
                    key: finding.rule_id,
                    label: labelOrName,
                    items: [finding],
                    bytes: finding.bytes,
                    partial: finding.partial,
                    risk: finding.risk == "safe" ? "safe" : "review",
                    reason: finding.reason,
                    discovered: finding.name.hasPrefix("\(labelOrName) · ")
                )
            }
        }
        return order.compactMap { map[$0] }.sorted { $0.bytes > $1.bytes }
    }
}

public extension StorageCleanupReport {
    /// Findings the engine marks eligible, largest first.
    var eligibleFindings: [StorageFinding] {
        findings.filter(\.eligible).sorted { $0.bytes > $1.bytes }
    }

    /// Ineligible findings that still take up space, largest first.
    var otherFindings: [StorageFinding] {
        findings.filter { !$0.eligible && $0.bytes > 0 }.sorted { $0.bytes > $1.bytes }
    }

    /// Bytes the safe and review findings could free.
    var freeableBytes: Int64 { safe_bytes + review_bytes }
}

public extension StorageHealthReading {
    /// True when the drive reports a failed self-test, a critical warning or media errors.
    var isWarning: Bool {
        passed == false || (critical_warning ?? 0) != 0 || (media_errors ?? 0) > 0
    }

    /// The used share of the drive's rated life in whole percent, its fraction dropped.
    var wholeWearPercent: Int? { wear_percent.map { Int($0) } }

    /// The nearest whole degree a temperature is shown as.
    static func wholeDegrees(_ celsius: Double) -> Int { Int(celsius.rounded()) }
}

/// How full a volume is, from its used share.
public enum StorageUsageLevel: Equatable, Sendable {
    case ok, warn, bad

    public init(usedFraction: Double) {
        self = usedFraction >= 0.85 ? .bad : usedFraction >= 0.6 ? .warn : .ok
    }
}

/// The smallest sizes a listing can be filtered to, in bytes; 0 is any size.
public let storageMinSizeChoices: [Int64] = [0, 100_000_000, 1_000_000_000, 10_000_000_000]

/// The readings that carry a value, as points in time order of the history, for one metric.
public func storageHealthSeries(
    _ history: [StorageHealthReading], _ pick: (StorageHealthReading) -> Double?
) -> [(at: Double, value: Double)] {
    history.compactMap { reading in pick(reading).map { (at: reading.at, value: $0) } }
}
