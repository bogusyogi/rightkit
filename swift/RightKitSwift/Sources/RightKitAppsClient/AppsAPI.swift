import Foundation

// Wire types of the apps inventory: installed apps, leftovers to uninstall, update checks,
// startup items. The JSON keys follow the engine's wire format.

public enum AppsAPI {
    public struct Entry: Decodable, Sendable, Hashable, Identifiable {
        public let name: String
        public let path: String
        public let bundleId: String?
        public let version: String?
        public let sizeBytes: Int64
        public let lastUsed: Int64?
        public let running: Bool
        public let protectedReason: String?

        public init(
            name: String,
            path: String,
            bundleId: String?,
            version: String?,
            sizeBytes: Int64,
            lastUsed: Int64?,
            running: Bool,
            protectedReason: String?
        ) {
            self.name = name
            self.path = path
            self.bundleId = bundleId
            self.version = version
            self.sizeBytes = sizeBytes
            self.lastUsed = lastUsed
            self.running = running
            self.protectedReason = protectedReason
        }

        public var id: String { path }

        enum CodingKeys: String, CodingKey {
            case name
            case path
            case bundleId = "bundle_id"
            case version
            case sizeBytes = "size_bytes"
            case lastUsed = "last_used"
            case running
            case protectedReason = "protected"
        }
    }

    public struct Cached: Decodable, Sendable {
        public let savedAt: Int64?
        public let apps: [Entry]

        public init(savedAt: Int64?, apps: [Entry]) {
            self.savedAt = savedAt
            self.apps = apps
        }

        enum CodingKeys: String, CodingKey {
            case savedAt = "saved_at"
            case apps
        }
    }

    public struct Related: Decodable, Sendable, Hashable, Identifiable {
        public let path: String
        public let label: String
        public let location: String
        public let exact: Bool
        public let confidence: String
        public let reason: String
        public let admin: Bool
        public let sizeBytes: Int64
        public let preselected: Bool

        public init(
            path: String,
            label: String,
            location: String,
            exact: Bool,
            confidence: String,
            reason: String,
            admin: Bool,
            sizeBytes: Int64,
            preselected: Bool
        ) {
            self.path = path
            self.label = label
            self.location = location
            self.exact = exact
            self.confidence = confidence
            self.reason = reason
            self.admin = admin
            self.sizeBytes = sizeBytes
            self.preselected = preselected
        }

        public var id: String { path }

        enum CodingKeys: String, CodingKey {
            case path
            case label
            case location
            case exact
            case confidence
            case reason
            case admin
            case sizeBytes = "size_bytes"
            case preselected
        }
    }

    public struct Background: Decodable, Sendable, Hashable {
        public let kind: String
        public let label: String
        public let path: String?

        public init(kind: String, label: String, path: String?) {
            self.kind = kind
            self.label = label
            self.path = path
        }
    }

    public struct Detail: Decodable, Sendable {
        public let app: Entry
        public let items: [Related]
        public let background: [Background]
        public let receipts: [String]

        public init(app: Entry, items: [Related], background: [Background], receipts: [String]) {
            self.app = app
            self.items = items
            self.background = background
            self.receipts = receipts
        }
    }

    public struct UninstallParams: Encodable, Sendable {
        public let path: String
        public let bundleId: String?
        public let items: [String]

        public init(path: String, bundleId: String?, items: [String]) {
            self.path = path
            self.bundleId = bundleId
            self.items = items
        }

        enum CodingKeys: String, CodingKey {
            case path
            case bundleId
            case items
        }

        public func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(path, forKey: .path)
            try container.encode(bundleId, forKey: .bundleId)
            try container.encode(items, forKey: .items)
        }
    }

    public struct UninstallResult: Decodable, Sendable {
        public struct Moved: Decodable, Sendable, Hashable {
            public let path: String
            public let bytes: Int64

            public init(path: String, bytes: Int64) {
                self.path = path
                self.bytes = bytes
            }
        }

        public struct Failed: Decodable, Sendable, Hashable {
            public let path: String
            public let error: String

            public init(path: String, error: String) {
                self.path = path
                self.error = error
            }
        }

        public let moved: [Moved]
        public let failed: [Failed]
        public let bytesMoved: Int64
        public let movedBytes: Int64

        public init(moved: [Moved], failed: [Failed], bytesMoved: Int64, movedBytes: Int64) {
            self.moved = moved
            self.failed = failed
            self.bytesMoved = bytesMoved
            self.movedBytes = movedBytes
        }

        enum CodingKeys: String, CodingKey {
            case moved
            case failed
            case bytesMoved = "bytes_moved"
            case movedBytes = "moved_bytes"
        }
    }

    public struct Update: Decodable, Sendable, Hashable {
        public let path: String
        public let name: String
        public let bundleId: String?
        public let installedVersion: String?
        public let source: String
        public let state: String
        public let latestVersion: String?
        public let cask: String?
        public let storeUrl: String?
        public let reason: String?
        public let checkedAt: Int64

        public init(
            path: String,
            name: String,
            bundleId: String?,
            installedVersion: String?,
            source: String,
            state: String,
            latestVersion: String?,
            cask: String?,
            storeUrl: String?,
            reason: String?,
            checkedAt: Int64
        ) {
            self.path = path
            self.name = name
            self.bundleId = bundleId
            self.installedVersion = installedVersion
            self.source = source
            self.state = state
            self.latestVersion = latestVersion
            self.cask = cask
            self.storeUrl = storeUrl
            self.reason = reason
            self.checkedAt = checkedAt
        }

        enum CodingKeys: String, CodingKey {
            case path
            case name
            case bundleId = "bundle_id"
            case installedVersion = "installed_version"
            case source
            case state
            case latestVersion = "latest_version"
            case cask
            case storeUrl = "store_url"
            case reason
            case checkedAt = "checked_at"
        }
    }

    public struct UpdateReport: Decodable, Sendable {
        public let checkedAt: Int64?
        public let apps: [Update]

        public init(checkedAt: Int64?, apps: [Update]) {
            self.checkedAt = checkedAt
            self.apps = apps
        }

        enum CodingKeys: String, CodingKey {
            case checkedAt = "checked_at"
            case apps
        }
    }

    public struct StartupItem: Decodable, Sendable, Hashable {
        public let name: String
        public let kind: String
        public let scope: String
        public let path: String?
        public let program: String?
        public let enabled: Bool?
        public let vendor: String?

        public init(
            name: String,
            kind: String,
            scope: String,
            path: String?,
            program: String?,
            enabled: Bool?,
            vendor: String?
        ) {
            self.name = name
            self.kind = kind
            self.scope = scope
            self.path = path
            self.program = program
            self.enabled = enabled
            self.vendor = vendor
        }
    }

    public struct StartupReport: Decodable, Sendable {
        public let rows: [StartupItem]
        public let notes: [String]

        public init(rows: [StartupItem], notes: [String]) {
            self.rows = rows
            self.notes = notes
        }
    }

    public struct PathParams: Encodable, Sendable {
        public let path: String

        public init(path: String) {
            self.path = path
        }
    }

    public struct PathsParams: Encodable, Sendable {
        public let paths: [String]

        public init(paths: [String]) {
            self.paths = paths
        }
    }

    public struct ForceParams: Encodable, Sendable {
        public let force: Bool

        public init(force: Bool) {
            self.force = force
        }
    }
}
