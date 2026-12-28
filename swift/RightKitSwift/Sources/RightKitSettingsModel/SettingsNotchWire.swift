import Foundation
import RightKitLLM

public struct SettingsAppRef: Decodable, Sendable, Equatable {
    public var id: String
    public var name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct SettingsDisplay: Decodable, Sendable, Equatable {
    public var id: String
    public var name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct SettingsPermission: Decodable, Sendable, Equatable {
    public var id: String
    public var title: String
    public var why: String
    public var status: String
    public var required: Bool?
    public var needs: [String]?

    public init(id: String, title: String, why: String, status: String, required: Bool? = nil, needs: [String]? = nil) {
        self.id = id
        self.title = title
        self.why = why
        self.status = status
        self.required = required
        self.needs = needs
    }
}

public struct SettingsLimit: Decodable, Sendable, Equatable {
    public var label: String?
    public var usedFraction: Double?
    public var seconds: Double?

    public init(label: String? = nil, usedFraction: Double? = nil, seconds: Double? = nil) {
        self.label = label
        self.usedFraction = usedFraction
        self.seconds = seconds
    }
}

public struct SettingsClaudeWindow: Decodable, Sendable, Equatable {
    public var label: String
    public var usedFraction: Double
    public var resetsAt: Double
    public var seconds: Double?

    public init(label: String, usedFraction: Double, resetsAt: Double, seconds: Double? = nil) {
        self.label = label
        self.usedFraction = usedFraction
        self.resetsAt = resetsAt
        self.seconds = seconds
    }
}

public struct SettingsClaudeAccount: Decodable, Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var email: String?
    public var plan: String?
    public var active: Bool?
    public var onDisk: Bool?
    public var capturedAt: Double?
    public var windows: [SettingsClaudeWindow]?

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct SettingsAccount: Decodable, Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var connected: Bool?
    public var usesKeychain: Bool?
    public var refusedAccess: Bool?
    public var needsRenewal: Bool?
    public var summary: String?
    public var signInTitle: String?
    public var signInExplanation: String?
    public var limits: [SettingsLimit]?
    public var lastReadAt: String?
    public var lastError: String?
    public var notice: String?
    public var claudeAccounts: [SettingsClaudeAccount]?

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

public struct SettingsGauge: Decodable, Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var glyph: String?
    public var connected: Bool?
    public var order: Int?

    public init(id: String, name: String, glyph: String? = nil, connected: Bool? = nil, order: Int? = nil) {
        self.id = id
        self.name = name
        self.glyph = glyph
        self.connected = connected
        self.order = order
    }
}

public struct SettingsHotkeyState: Decodable, Sendable, Equatable {
    public var shortcut: String?
    public var display: String?
    public var error: String?

    public init(shortcut: String? = nil, display: String? = nil, error: String? = nil) {
        self.shortcut = shortcut
        self.display = display
        self.error = error
    }
}

public struct SettingsWindowShortcut: Decodable, Sendable, Equatable, Identifiable {
    public var id: String
    public var title: String
    public var group: String?
    public var groupTitle: String?
    public var shortcut: String?
    public var display: String?
    public var defaultShortcut: String?
    public var error: String?

    public enum CodingKeys: String, CodingKey {
        case id, title, group, groupTitle, shortcut, display, error
        case defaultShortcut = "default"
    }

    public init(id: String, title: String) {
        self.id = id
        self.title = title
    }
}

public struct SettingsWindowManagement: Decodable, Sendable, Equatable {
    public var enabled: Bool?
    public var actions: [SettingsWindowShortcut]?
    /// The display sleep shortcut.
    public var displayOff: SettingsHotkeyState?

    public init(enabled: Bool? = nil, actions: [SettingsWindowShortcut]? = nil, displayOff: SettingsHotkeyState? = nil) {
        self.enabled = enabled
        self.actions = actions
        self.displayOff = displayOff
    }
}

public struct SettingsCutPasteResult: Decodable, Sendable, Equatable {
    public var name: String
    public var ok: Bool
    public var detail: String

    public init(name: String, ok: Bool, detail: String) {
        self.name = name
        self.ok = ok
        self.detail = detail
    }
}

public struct SettingsConveniences: Decodable, Sendable, Equatable {
    public var accessibility: Bool?
    public var inputMonitoring: Bool?
    public var wanted: Bool?
    public var fnStatus: String?
    public var fnDetail: String?
    public var active: Bool?
    public var runningApps: [SettingsAppRef]?
    public var autoQuitApps: [SettingsAppRef]?
    public var cutPasteResults: [SettingsCutPasteResult]?
    public var windowManagement: SettingsWindowManagement?
    public var settingsHotkey: SettingsHotkeyState?

    public init() {}
}

public struct SettingsUpdateState: Decodable, Sendable, Equatable {
    public var current: String?
    public var build: String?
    public var available: String?
    public var previous: String?
    public var lastChecked: String?
    public var status: String?
    public var message: String?
    public var progress: Double?

    public init() {}
}

public struct SettingsNotchState: Sendable, Equatable {
    public var platform: String?
    public var permissions: [SettingsPermission]
    public var permissionErrors: [String: String]
    public var conveniences: SettingsConveniences
    public var version: String
    public var settings: [String: SettingsJSON]
    public var options: [String: [String]]
    public var displays: [SettingsDisplay]
    public var accounts: [SettingsAccount]
    public var gauges: [SettingsGauge]
    public var providerOrder: [String]
    public var launcherStatus: String?
    public var clipboardStatus: String?
    public var clipboardCount: Double
    public var clipboardBytes: Double
    public var helper: String
    public var helperError: String?
    public var updates: SettingsUpdateState
    public var hubProcess: String
    public var engineService: String
}

extension SettingsNotchState: Decodable {
    private enum Keys: String, CodingKey {
        case platform, permissions, permissionErrors, conveniences, version, settings, options, displays
        case accounts, gauges, providerOrder, launcherStatus, clipboardStatus, clipboardCount, clipboardBytes
        case helper, helperError, updates, hubProcess, engineService
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: Keys.self)
        platform = try container.decodeIfPresent(String.self, forKey: .platform)
        permissions = try container.decode([SettingsPermission].self, forKey: .permissions)
        permissionErrors = try container.decode([String: String].self, forKey: .permissionErrors)
        conveniences = try container.decode(SettingsConveniences.self, forKey: .conveniences)
        version = try container.decode(String.self, forKey: .version)
        settings = try container.decode([String: SettingsJSON].self, forKey: .settings)
        options = try container.decode([String: [String]].self, forKey: .options)
        displays = try container.decode([SettingsDisplay].self, forKey: .displays)
        accounts = try container.decode([SettingsAccount].self, forKey: .accounts)
        gauges = try container.decode([SettingsGauge].self, forKey: .gauges)
        providerOrder = try container.decode([String].self, forKey: .providerOrder)
        launcherStatus = try container.decode(String?.self, forKey: .launcherStatus)
        clipboardStatus = try container.decode(String?.self, forKey: .clipboardStatus)
        clipboardCount = try container.decode(Double.self, forKey: .clipboardCount)
        clipboardBytes = try container.decode(Double.self, forKey: .clipboardBytes)
        helper = try container.decode(String.self, forKey: .helper)
        helperError = try container.decode(String?.self, forKey: .helperError)
        updates = try container.decode(SettingsUpdateState.self, forKey: .updates)
        hubProcess = try container.decode(String.self, forKey: .hubProcess)
        engineService = try container.decode(String.self, forKey: .engineService)
    }
}

public extension SettingsNotchState {
    var isWindows: Bool { SettingsPlatform.isWindows || platform == "windows" }

    /// The published options over the defaults; an empty published list keeps the default.
    func options(over defaults: [String: [String]]) -> [String: [String]] {
        defaults.merging(options.filter { !$0.value.isEmpty }) { $1 }
    }

    static func settings(from data: Data) -> [String: SettingsJSON]? {
        struct Only: Decodable {
            var settings: [String: SettingsJSON]?
        }
        return (try? JSONDecoder().decode(Only.self, from: data))?.settings
    }

    static func decode(_ data: Data) -> SettingsNotchState? {
        try? JSONDecoder().decode(SettingsNotchState.self, from: data)
    }
}
