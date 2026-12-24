import Foundation
import RightKitEngineClient

// Wire types and engine client for the disk cleanup commands (cleanup_cached, cleanup_scan,
// cleanup_apply, cleanup_history, cleanup_restore). Moved from the app; only access modifiers
// and initialisers were added.

public enum CleanupAPI {
    public struct Finding: Decodable, Sendable, Hashable, Identifiable {
        public let id: String
        public let ruleId: String
        public let category: String
        public let name: String
        public let path: String
        public let bytes: Int64
        public let partial: Bool
        public let upperBound: Bool?
        public let risk: String
        public let eligible: Bool
        public let preselected: Bool
        public let reason: String
        public let action: String
        public let dev: String
        public let ino: String

        public init(
            id: String, ruleId: String, category: String, name: String, path: String, bytes: Int64, partial: Bool,
            upperBound: Bool?, risk: String, eligible: Bool, preselected: Bool, reason: String, action: String,
            dev: String, ino: String
        ) {
            self.id = id
            self.ruleId = ruleId
            self.category = category
            self.name = name
            self.path = path
            self.bytes = bytes
            self.partial = partial
            self.upperBound = upperBound
            self.risk = risk
            self.eligible = eligible
            self.preselected = preselected
            self.reason = reason
            self.action = action
            self.dev = dev
            self.ino = ino
        }

        enum CodingKeys: String, CodingKey {
            case id
            case ruleId = "rule_id"
            case category
            case name
            case path
            case bytes
            case partial
            case upperBound = "upper_bound"
            case risk
            case eligible
            case preselected
            case reason
            case action
            case dev
            case ino
        }

        public var isUpperBound: Bool { upperBound ?? false }

        public var movable: Bool {
            eligible && action == "Move to Trash" && (risk == "safe" || risk == "review") && !dev.isEmpty
                && !ino.isEmpty
        }
    }

    public struct ChromeSnapshots: Decodable, Sendable, Hashable {
        public let count: Int
        public let apparentBytes: Int64
        public let reclaimableBytes: Int64
        public let reclaimableKnown: Bool
        public let running: Bool
        public let sinceAt: Int64?
        public let sinceCount: Int?

        public init(
            count: Int, apparentBytes: Int64, reclaimableBytes: Int64, reclaimableKnown: Bool, running: Bool,
            sinceAt: Int64?, sinceCount: Int?
        ) {
            self.count = count
            self.apparentBytes = apparentBytes
            self.reclaimableBytes = reclaimableBytes
            self.reclaimableKnown = reclaimableKnown
            self.running = running
            self.sinceAt = sinceAt
            self.sinceCount = sinceCount
        }

        enum CodingKeys: String, CodingKey {
            case count
            case apparentBytes = "apparent_bytes"
            case reclaimableBytes = "reclaimable_bytes"
            case reclaimableKnown = "reclaimable_known"
            case running
            case sinceAt = "since_at"
            case sinceCount = "since_count"
        }
    }

    public struct Report: Decodable, Sendable {
        public let chromeSnapshots: ChromeSnapshots?
        public let findings: [Finding]
        public let safeBytes: Int64
        public let reviewBytes: Int64
        public let scannedAt: Int64

        public init(
            chromeSnapshots: ChromeSnapshots?, findings: [Finding], safeBytes: Int64, reviewBytes: Int64,
            scannedAt: Int64
        ) {
            self.chromeSnapshots = chromeSnapshots
            self.findings = findings
            self.safeBytes = safeBytes
            self.reviewBytes = reviewBytes
            self.scannedAt = scannedAt
        }

        enum CodingKeys: String, CodingKey {
            case chromeSnapshots = "chrome_snapshots"
            case findings
            case safeBytes = "safe_bytes"
            case reviewBytes = "review_bytes"
            case scannedAt = "scanned_at"
        }
    }

    public struct Skipped: Decodable, Sendable, Hashable {
        public let path: String
        public let reason: String

        public init(path: String, reason: String) {
            self.path = path
            self.reason = reason
        }
    }

    public struct VolumeFree: Decodable, Sendable, Hashable {
        public let volume: String
        public let beforeAvailable: Int64
        public let afterAvailable: Int64

        public init(volume: String, beforeAvailable: Int64, afterAvailable: Int64) {
            self.volume = volume
            self.beforeAvailable = beforeAvailable
            self.afterAvailable = afterAvailable
        }

        enum CodingKeys: String, CodingKey {
            case volume
            case beforeAvailable = "before_available"
            case afterAvailable = "after_available"
        }
    }

    public struct ApplyResult: Decodable, Sendable {
        public let movedItems: Int
        public let movedBytes: Int64
        public let skipped: [Skipped]
        public let activityId: String?
        public let warnings: [String]?
        public let freeSpace: [VolumeFree]?

        public init(
            movedItems: Int, movedBytes: Int64, skipped: [Skipped], activityId: String?, warnings: [String]?,
            freeSpace: [VolumeFree]?
        ) {
            self.movedItems = movedItems
            self.movedBytes = movedBytes
            self.skipped = skipped
            self.activityId = activityId
            self.warnings = warnings
            self.freeSpace = freeSpace
        }

        enum CodingKeys: String, CodingKey {
            case movedItems = "moved_items"
            case movedBytes = "moved_bytes"
            case skipped
            case activityId = "activity_id"
            case warnings
            case freeSpace = "free_space"
        }
    }

    public struct RestoreResult: Decodable, Sendable {
        public let restoredItems: Int
        public let restoredBytes: Int64
        public let skipped: [Skipped]
        public let warnings: [String]?

        public init(restoredItems: Int, restoredBytes: Int64, skipped: [Skipped], warnings: [String]?) {
            self.restoredItems = restoredItems
            self.restoredBytes = restoredBytes
            self.skipped = skipped
            self.warnings = warnings
        }

        enum CodingKeys: String, CodingKey {
            case restoredItems = "restored_items"
            case restoredBytes = "restored_bytes"
            case skipped
            case warnings
        }
    }

    public struct ActivityItem: Decodable, Sendable, Hashable {
        public let path: String
        public let trashPath: String?
        public let bytes: Int64
        public let restored: Bool?
        public let interrupted: String?

        public init(path: String, trashPath: String?, bytes: Int64, restored: Bool?, interrupted: String?) {
            self.path = path
            self.trashPath = trashPath
            self.bytes = bytes
            self.restored = restored
            self.interrupted = interrupted
        }

        enum CodingKeys: String, CodingKey {
            case path
            case trashPath = "trash_path"
            case bytes
            case restored
            case interrupted
        }

        public var isRestored: Bool { restored ?? false }
    }

    public struct Activity: Decodable, Sendable, Hashable, Identifiable {
        public let id: String
        public let at: Int64
        public let bytes: Int64
        public let items: [ActivityItem]
        public let skipped: Int?
        public let unknown: Int?
        public let recovered: Bool?
        public let freeSpace: [VolumeFree]?

        public init(
            id: String, at: Int64, bytes: Int64, items: [ActivityItem], skipped: Int?, unknown: Int?,
            recovered: Bool?, freeSpace: [VolumeFree]?
        ) {
            self.id = id
            self.at = at
            self.bytes = bytes
            self.items = items
            self.skipped = skipped
            self.unknown = unknown
            self.recovered = recovered
            self.freeSpace = freeSpace
        }

        enum CodingKeys: String, CodingKey {
            case id
            case at
            case bytes
            case items
            case skipped
            case unknown
            case recovered
            case freeSpace = "free_space"
        }
    }

    public struct History: Decodable, Sendable {
        public let actions: [Activity]
        public let warnings: [String]

        public init(actions: [Activity], warnings: [String]) {
            self.actions = actions
            self.warnings = warnings
        }
    }

    public struct ApplyItem: Encodable, Sendable {
        public let ruleId: String
        public let path: String
        public let dev: String
        public let ino: String

        public init(ruleId: String, path: String, dev: String, ino: String) {
            self.ruleId = ruleId
            self.path = path
            self.dev = dev
            self.ino = ino
        }

        enum CodingKeys: String, CodingKey {
            case ruleId = "rule_id"
            case path
            case dev
            case ino
        }
    }

    public struct ApplyParams: Encodable, Sendable {
        public let items: [ApplyItem]

        public init(items: [ApplyItem]) { self.items = items }
    }

    public struct RestoreParams: Encodable, Sendable {
        public let id: String

        public init(id: String) { self.id = id }
    }
}

public struct CleanupClient: Sendable {
    public let engine: any EngineClient

    public init(engine: any EngineClient) {
        self.engine = engine
    }

    public func cached() async throws -> CleanupAPI.Report? {
        try await Self.cached { [engine] in try await engine.call($0, params: $1, timeout: .seconds(15)) }
    }

    /// As `cached()`, for a host that reaches the engine through a link of its own.
    public static func cached(
        call: @Sendable (_ method: String, _ params: Data) async throws -> Data
    ) async throws -> CleanupAPI.Report? {
        let data = try await call("cleanup_cached", Data("{}".utf8))
        if String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines) == "null" {
            return nil
        }
        return try JSONDecoder().decode(CleanupAPI.Report.self, from: data)
    }

    public func scan() async throws -> CleanupAPI.Report {
        try await engine.call("cleanup_scan", EngineEmpty(), as: CleanupAPI.Report.self, timeout: .seconds(900))
    }

    public func apply(_ items: [CleanupAPI.Finding]) async throws -> CleanupAPI.ApplyResult {
        let params = CleanupAPI.ApplyParams(
            items: items.map { CleanupAPI.ApplyItem(ruleId: $0.ruleId, path: $0.path, dev: $0.dev, ino: $0.ino) }
        )
        return try await engine.call("cleanup_apply", params, as: CleanupAPI.ApplyResult.self, timeout: .seconds(900))
    }

    public func history() async throws -> CleanupAPI.History {
        try await engine.call("cleanup_history", EngineEmpty(), as: CleanupAPI.History.self, timeout: .seconds(60))
    }

    public func restore(id: String) async throws -> CleanupAPI.RestoreResult {
        try await engine.call(
            "cleanup_restore",
            CleanupAPI.RestoreParams(id: id),
            as: CleanupAPI.RestoreResult.self,
            timeout: .seconds(600)
        )
    }
}
