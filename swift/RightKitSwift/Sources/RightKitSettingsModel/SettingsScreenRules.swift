import Foundation
import RightKitLLM

// The pure rules behind the settings pages: reading the notch settings map, ordering and
// grouping rows, and the status of a permission. Wording, tone and layout stay in the app.

/// Reads of the notch settings map. A missing key reads as the empty value.
public enum SettingsValues {
    /// The boolean at a key, or false when it is missing or not a boolean.
    public static func flag(_ settings: [String: SettingsJSON]?, _ key: String) -> Bool {
        if case .bool(let value)? = settings?[key] { return value }
        return false
    }

    /// Whether the key has any value.
    public static func has(_ settings: [String: SettingsJSON]?, _ key: String) -> Bool {
        settings?[key] != nil
    }

    /// The non-empty text at a key, or nil.
    public static func text(_ settings: [String: SettingsJSON]?, _ key: String) -> String? {
        if case .string(let value)? = settings?[key], !value.isEmpty { return value }
        return nil
    }

    /// The text items of the array at a key, or nil when the value is not an array.
    public static func stringArray(_ settings: [String: SettingsJSON]?, _ key: String) -> [String]? {
        guard case .array(let items)? = settings?[key] else { return nil }
        return items.compactMap { $0.stringValue }
    }

    /// The `set` command that changes one flag in the notch.
    public static func setFlagCommand(_ key: String, _ value: Bool) -> [String: SettingsJSON] {
        ["command": .string("set"), "key": .string(key), "value": .bool(value)]
    }
}

/// The gauge rows: their saved order, the connected count, and one step of a move.
public enum SettingsGauges {
    /// The gauges sorted by their order; a missing order counts as 0.
    public static func inOrder(_ gauges: [SettingsGauge]) -> [SettingsGauge] {
        gauges.sorted { ($0.order ?? 0) < ($1.order ?? 0) }
    }

    /// How many of the gauges are connected.
    public static func connectedCount(_ gauges: [SettingsGauge]) -> Int {
        gauges.filter { $0.connected == true }.count
    }

    /// The ids with the one at `index` swapped one step by `offset`, or nil when that step is off the list.
    public static func moved(_ ids: [String], at index: Int, by offset: Int) -> [String]? {
        let target = index + offset
        if target < 0 || target >= ids.count { return nil }
        var next = ids
        next.swapAt(index, target)
        return next
    }
}

/// One group of window shortcuts, in the order its first action appeared.
public struct SettingsWindowShortcutGroup: Sendable, Equatable {
    public var id: String
    public var title: String
    public var actions: [SettingsWindowShortcut]

    public init(id: String, title: String, actions: [SettingsWindowShortcut]) {
        self.id = id
        self.title = title
        self.actions = actions
    }
}

public enum SettingsWindowShortcuts {
    /// The actions grouped by their group id, in first-seen order. A group takes the group title
    /// of its first action, and falls back to the id.
    public static func groups(_ actions: [SettingsWindowShortcut]) -> [SettingsWindowShortcutGroup] {
        var order: [String] = []
        var titles: [String: String] = [:]
        var byGroup: [String: [SettingsWindowShortcut]] = [:]
        for action in actions {
            let group = action.group ?? ""
            if byGroup[group] == nil {
                order.append(group)
                titles[group] = action.groupTitle ?? group
            }
            byGroup[group, default: []].append(action)
        }
        return order.map { group in
            SettingsWindowShortcutGroup(id: group, title: titles[group] ?? group, actions: byGroup[group] ?? [])
        }
    }
}

/// The status rules of the permission rows.
public enum SettingsPermissionRules {
    /// Full Disk Access reads as granted but the hub has not reported it yet, so it is still being checked.
    public static func awaitingHub(_ permission: SettingsPermission, hub: String?) -> Bool {
        permission.id == "fullDiskAccess" && permission.status == "granted" && hub == nil
    }

    /// Full Disk Access reads as granted but the hub reports another value, so the app must restart to apply it.
    public static func restartNeeded(_ permission: SettingsPermission, hub: String?) -> Bool {
        permission.id == "fullDiskAccess" && permission.status == "granted" && hub != nil && hub != "granted"
    }

    /// How many required permissions are not granted.
    public static func missingRequired(_ permissions: [SettingsPermission]) -> Int {
        permissions.filter { $0.required == true && $0.status != "granted" }.count
    }

    /// The local network status of nearby sharing: "off", "needsApproval", "granted" or "unknown".
    public static func localNetworkStatus(nearby: Bool, network: String?) -> String {
        let blocked = nearby && network == "blocked"
        let granted = nearby && network == "granted"
        return !nearby ? "off" : blocked ? "needsApproval" : granted ? "granted" : "unknown"
    }
}

/// The counts of a stale-permission clean-up.
public enum SettingsStaleRules {
    /// How many of the reset outcomes succeeded.
    public static func clearedCount(_ results: [SettingsResetOutcome]?) -> Int {
        results?.filter { $0.ok }.count ?? 0
    }

    /// The reset outcomes that failed.
    public static func failures(_ results: [SettingsResetOutcome]?) -> [SettingsResetOutcome] {
        results?.filter { !$0.ok } ?? []
    }
}

/// The lists of apps in the Auto Quit setting, by id.
public enum SettingsAppLists {
    /// The ids of the listed apps without the one with `id`.
    public static func removing(_ apps: [SettingsAppRef], id: String) -> [String] {
        apps.map { $0.id }.filter { $0 != id }
    }

    /// The ids of the listed apps with `id` added at the end.
    public static func adding(_ apps: [SettingsAppRef], id: String) -> [String] {
        apps.map { $0.id } + [id]
    }

    /// The running apps that are not in the listed apps yet.
    public static func addable(running: [SettingsAppRef], listed apps: [SettingsAppRef]) -> [SettingsAppRef] {
        let listed = apps.map { $0.id }
        return running.filter { !listed.contains($0.id) }
    }
}

/// The lists of tools in the settings toggles.
public enum SettingsToggles {
    /// The off-list after one tool is switched on or off.
    public static func offList(_ off: [String], id: String, on: Bool) -> [String] {
        on ? off.filter { $0 != id } : off + [id]
    }

    /// The chosen wheel tools after one is switched on or off, kept in the wheel's order.
    public static func wheelChoice(order: [String], chosen: [String], id: String, on: Bool) -> [String] {
        order.filter { $0 == id ? on : chosen.contains($0) }
    }
}

/// The provider's own window labels that the account rules match. The host passes them.
public struct SettingsWindowLabels: Sendable, Equatable {
    public var session: String
    public var weekly: String
    public var allModels: String

    public init(session: String, weekly: String, allModels: String) {
        self.session = session
        self.weekly = weekly
        self.allModels = allModels
    }
}

/// Which usage windows an account row shows, and the order of the accounts.
public enum SettingsAccountRules {
    public enum WindowKind: Sendable, Equatable {
        case session
        case weekly
        case labelled(String)
    }

    public struct Column: Sendable, Equatable {
        public var kind: WindowKind
        public var window: SettingsClaudeWindow?

        public init(kind: WindowKind, window: SettingsClaudeWindow?) {
            self.kind = kind
            self.window = window
        }
    }

    /// The 5-hour window and the 6 to 8 day window (the all-models one first). With neither,
    /// the first two windows by their own labels.
    public static func windows(_ windows: [SettingsClaudeWindow], labels: SettingsWindowLabels) -> [Column] {
        let hour = 3600.0
        let session = windows.first { ($0.seconds).map { abs($0 - 5 * hour) < 60 } ?? false }
        let weeklies = windows.filter { ($0.seconds).map { $0 >= 6 * 24 * hour && $0 <= 8 * 24 * hour } ?? false }
        let weekly = weeklies.first { $0.label == labels.allModels } ?? weeklies.first
        var rows: [Column] = []
        if let session { rows.append(Column(kind: .session, window: session)) }
        if let weekly { rows.append(Column(kind: .weekly, window: weekly)) }
        if !rows.isEmpty { return rows }
        return windows.prefix(2).map { window in
            let kind: WindowKind =
                window.label == labels.session
                ? .session : window.label == labels.weekly ? .weekly : .labelled(window.label)
            return Column(kind: kind, window: window)
        }
    }

    /// The windows with the missing session or weekly column filled in as empty.
    public static func columns(_ list: [SettingsClaudeWindow], labels: SettingsWindowLabels) -> [Column] {
        let found = windows(list, labels: labels)
        if !found.isEmpty && !found.allSatisfy({ $0.kind == .session || $0.kind == .weekly }) { return found }
        return [WindowKind.session, .weekly].map { kind in
            Column(kind: kind, window: found.first { $0.kind == kind }?.window)
        }
    }

    /// The accounts in provider order; unlisted providers follow in their given order.
    public static func ordered(_ accounts: [SettingsAccount], providerOrder: [String]) -> [SettingsAccount] {
        func rank(_ id: String) -> Int { providerOrder.firstIndex(of: id) ?? 999 }
        return accounts.enumerated()
            .sorted { (rank($0.element.id), $0.offset) < (rank($1.element.id), $1.offset) }
            .map { $0.element }
    }
}

/// The orders and names of the nearby page.
public enum SettingsNearbyRules {
    /// Present devices first, then the most recently seen.
    public static func trustedOrder(_ devices: [SettingsTrustDevice]) -> [SettingsTrustDevice] {
        devices.sorted { left, right in
            let leftPresent = left.present == true
            let rightPresent = right.present == true
            if leftPresent != rightPresent { return leftPresent }
            return (left.lastSeenMs ?? 0) > (right.lastSeenMs ?? 0)
        }
    }

    /// Each device with a chat once, devices with a local chat first.
    public static func chatDevices(_ chats: [SettingsChatRow]) -> [String] {
        var seen: [String] = []
        for chat in chats {
            let device = chat.device ?? ""
            if !seen.contains(device) { seen.append(device) }
        }
        let local = seen.filter { device in chats.contains { ($0.device ?? "") == device && $0.local == true } }
        return local + seen.filter { !local.contains($0) }
    }

    /// The last component of a path written with either separator, or empty.
    public static func folderName(_ path: String?) -> String {
        (path ?? "").split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
    }
}

/// How a settings search reads a query.
public enum SettingsSearchRules {
    /// The lower-case words of a query.
    public static func words(_ query: String) -> [String] {
        query.lowercased().split(whereSeparator: { $0 == " " || $0 == "\t" || $0 == "\n" }).map { String($0) }
    }

    /// Whether every word appears in the text.
    public static func matches(_ text: String, _ words: [String]) -> Bool {
        let haystack = text.lowercased()
        for word in words where !haystack.contains(word) {
            return false
        }
        return true
    }
}
