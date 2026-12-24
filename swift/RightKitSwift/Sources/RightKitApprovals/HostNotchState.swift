#if os(macOS)
import Foundation
import RightKitSystem

/// The state file, schema 1, that the process owning the notch publishes for a Hub.
public struct HostNotchState {
    public struct Gauge {
        public var id: String
        public var name: String
        public var glyph: String
        public var isConnected: Bool

        public init(id: String, name: String, glyph: String, isConnected: Bool) {
            self.id = id
            self.name = name
            self.glyph = glyph
            self.isConnected = isConnected
        }
    }

    public struct Account {
        public struct Limit {
            public var label: String
            public var usedFraction: Double?
            public var seconds: TimeInterval?

            public init(label: String, usedFraction: Double?, seconds: TimeInterval?) {
                self.label = label
                self.usedFraction = usedFraction
                self.seconds = seconds
            }
        }

        public struct Reading {
            public var limits: [Limit]
            public var readAt: Date?
            public var lastError: String?
            public var notice: String?

            public init(limits: [Limit], readAt: Date?, lastError: String?, notice: String?) {
                self.limits = limits
                self.readAt = readAt
                self.lastError = lastError
                self.notice = notice
            }
        }

        public struct Profile {
            public var summary: String
            public var label: String?
            public var plan: String?

            public init(summary: String, label: String?, plan: String?) {
                self.summary = summary
                self.label = label
                self.plan = plan
            }
        }

        public var id: String
        public var name: String
        public var isConnected: Bool
        public var usesKeychain: Bool
        public var refusedAccess: Bool
        public var keychainFallbackAgreed: Bool
        public var needsRenewal: Bool
        public var signInExplanation: String
        public var profile: Profile?
        public var reading: Reading?
        /// The saved Claude accounts, as their book publishes them.
        public var claudeAccounts: Any?
        public var claudeCliAccount: Any?
        public var signInTitle: String?
        public var signInError: String?

        public init(id: String, name: String, isConnected: Bool, usesKeychain: Bool, refusedAccess: Bool,
                    keychainFallbackAgreed: Bool, needsRenewal: Bool, signInExplanation: String) {
            self.id = id
            self.name = name
            self.isConnected = isConnected
            self.usesKeychain = usesKeychain
            self.refusedAccess = refusedAccess
            self.keychainFallbackAgreed = keychainFallbackAgreed
            self.needsRenewal = needsRenewal
            self.signInExplanation = signInExplanation
        }

        fileprivate func row(_ stamp: ISO8601DateFormatter) -> [String: Any] {
            var row: [String: Any] = [
                "id": id,
                "name": name,
                "connected": isConnected,
                "usesKeychain": usesKeychain,
                "refusedAccess": refusedAccess,
                "keychainFallbackAgreed": keychainFallbackAgreed,
                "needsRenewal": needsRenewal,
                "signInExplanation": signInExplanation,
            ]
            if let profile {
                row["summary"] = profile.summary
                row["label"] = profile.label ?? NSNull()
                row["plan"] = profile.plan ?? NSNull()
            }
            if let reading {
                row["limits"] = reading.limits.compactMap { limit -> [String: Any]? in
                    guard let used = limit.usedFraction else { return nil }
                    var entry: [String: Any] = ["label": limit.label, "usedFraction": used]
                    if let seconds = limit.seconds { entry["seconds"] = seconds }
                    return entry
                }
                if let readAt = reading.readAt { row["lastReadAt"] = stamp.string(from: readAt) }
                if let lastError = reading.lastError { row["lastError"] = lastError }
                if let notice = reading.notice { row["notice"] = notice }
            }
            if let claudeAccounts { row["claudeAccounts"] = claudeAccounts }
            if let claudeCliAccount { row["claudeCliAccount"] = claudeCliAccount }
            if let signInTitle { row["signInTitle"] = signInTitle }
            if let signInError { row["signInError"] = signInError }
            return row
        }
    }

    public var product: String
    public var version: String
    public var settings: [String: Any] = [:]
    public var options: [String: [String]] = [:]
    public var displays: [(id: String, name: String)] = []
    public var accounts: [Account] = []
    public var gauges: [Gauge] = []
    public var conveniences: [String: Any] = [:]
    public var launcherStatus: String?
    public var clipboardStatus: String?
    public var clipboardCount = 0
    public var clipboardBytes = 0
    public var helper = ""
    public var membrane = ""
    public var membraneBinary: URL?
    public var hubProcess = ""
    public var engineService = ""
    public var helperError: String?
    public var permissions: [RightKitPermissionEntry] = []
    public var permissionErrors: [String: String] = [:]
    public var driveAlertID: String?
    public var updates: [String: Any] = [:]
    public var system: Any = NSNull()

    public init(product: String, version: String) {
        self.product = product
        self.version = version
    }

    /// Takes every setting of the table, with the allowed values of those that are choices.
    public mutating func read<Owner>(_ table: [String: RightKitSettingAccess<Owner>], from owner: Owner) {
        for (key, setting) in table {
            settings[key] = setting.get(owner)
            if let choices = setting.options { options[key] = choices }
        }
    }

    /// Offers `names` for each of `keys` that holds a sound, keeping a saved name that is gone.
    public mutating func offerSounds(_ names: [String], for keys: [String]) {
        for key in keys {
            guard let current = settings[key] as? String else { continue }
            options[key] = names.contains(current) || current.isEmpty ? names : names + [current]
        }
    }

    /// The file's bytes. `launchAtLogin` says what the login item is, whatever the saved setting asks.
    public func data() -> Data? {
        var values = settings
        values["launchAtLogin"] = permissions.first { $0.id == "login" }?.status == .granted
        let stamp = ISO8601DateFormatter()
        let state: [String: Any] = [
            "schema": 1,
            "product": product,
            "version": version,
            "settings": values,
            "options": options,
            "displays": displays.map { ["id": $0.id, "name": $0.name] },
            "accounts": accounts.map { $0.row(stamp) },
            "providerOrder": accounts.map(\.id),
            "gauges": gauges.enumerated().map { index, gauge -> [String: Any] in
                ["id": gauge.id, "name": gauge.name, "glyph": gauge.glyph,
                 "connected": gauge.isConnected, "order": index]
            },
            "conveniences": conveniences,
            "launcherStatus": launcherStatus ?? NSNull(),
            "clipboardStatus": clipboardStatus ?? NSNull(),
            "clipboardCount": clipboardCount,
            "clipboardBytes": clipboardBytes,
            "helper": helper,
            "membrane": membrane,
            "membraneBinary": membraneBinary.map { ["path": $0.path] as [String: Any] }
                ?? ["path": NSNull(), "reason": "not installed"],
            "hubProcess": hubProcess,
            "engineService": engineService,
            "helperError": helperError ?? NSNull(),
            "permissions": permissions.map(\.snapshot),
            "permissionErrors": permissionErrors,
            "driveAlertID": driveAlertID ?? NSNull(),
            "updates": updates,
            "system": system,
        ]
        return try? JSONSerialization.data(withJSONObject: state, options: [.sortedKeys])
    }
}
#endif
