import Foundation
import RightKitHub
import RightKitLLM
import RightKitPresentation
import RightKitSystem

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

    /// A connected gauge that is the only one left on cannot be turned off.
    public static func isLastOn(connected: Bool, connectedCount: Int) -> Bool {
        connected && connectedCount <= 1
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
    /// What turning a shortcut on or off does.
    public enum Change: Sendable, Equatable {
        case write(String)
        /// The action has no default, so the person records one.
        case record
    }

    public static func change(_ action: SettingsWindowShortcut, on: Bool) -> Change {
        if !on { return .write("") }
        guard let fallback = action.defaultShortcut, !fallback.isEmpty else { return .record }
        return .write(fallback)
    }

    /// The value that puts every shortcut back to its default: the Windows notch keeps a list, the Mac one a map.
    public static func resetValue(windows: Bool) -> SettingsJSON { windows ? .array([]) : .object([:]) }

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

/// What a permission row shows: the hub's own reading can overrule the reported status.
public enum SettingsPermissionState: Sendable, Equatable {
    case checking
    case restartNeeded
    case reported(String)

    public init(_ permission: SettingsPermission, hub: String?) {
        if SettingsPermissionRules.awaitingHub(permission, hub: hub) {
            self = .checking
        } else if SettingsPermissionRules.restartNeeded(permission, hub: hub) {
            self = .restartNeeded
        } else {
            self = .reported(permission.status)
        }
    }

    /// The status the row acts on.
    public var status: String {
        switch self {
        case .checking: return "unknown"
        case .restartNeeded: return "needsApproval"
        case .reported(let status): return status
        }
    }

    /// Whether there is still something to ask for.
    public var canRequest: Bool { status != "granted" }

    /// What the row's button does.
    public func action(for permission: SettingsPermission) -> SettingsPermissionAction {
        if permission.id == "finderMenu" { return .turnOn }
        if permission.id == "automation" { return .allow }
        return permission.isFullDiskAccess || status == "needsApproval" ? .openSettings : .allow
    }
}

public enum SettingsPermissionAction: Sendable, Equatable {
    case turnOn
    case allow
    case openSettings
}

extension SettingsPermission {
    public var isFullDiskAccess: Bool { id == "fullDiskAccess" }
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

/// Whether the privileged helper is installed.
public enum SettingsHelperStatus: Sendable, Equatable {
    case enabled
    case waitingForApproval
    case missing
    case off

    public init(_ status: String) {
        switch status {
        case "enabled": self = .enabled
        case "requiresApproval": self = .waitingForApproval
        case "notFound": self = .missing
        default: self = .off
        }
    }

    public var isOn: Bool { self == .enabled || self == .waitingForApproval }
}

/// The hub process as the notch reports it. The detail of a latched one follows the colon as sent.
public enum SettingsHubProcess: Sendable, Equatable {
    case running
    case starting
    case restarting
    case notInstalled
    case latched(String)
    case other(String)

    public init(_ status: String) {
        switch status {
        case "running": self = .running
        case "starting": self = .starting
        case "restarting": self = .restarting
        case "not installed": self = .notInstalled
        default:
            self = status.hasPrefix("latched:") ? .latched(String(status.dropFirst("latched:".count))) : .other(status)
        }
    }
}

/// An engine process that needs attention, with the detail as sent.
public enum SettingsEngineTrouble: Sendable, Equatable {
    case paused(String)
    case stalled(String)

    public init?(_ status: String) {
        if status.hasPrefix("paused:") {
            self = .paused(String(status.dropFirst("paused:".count)))
        } else if status.hasPrefix("stalled:") {
            self = .stalled(String(status.dropFirst("stalled:".count)))
        } else {
            return nil
        }
    }
}

public enum SettingsUpdatePhase: Sendable, Equatable {
    case checking
    case upToDate
    case available
    case downloading(progress: Double?)
    case installing
    case failed
    case notChecked
}

extension SettingsUpdateState {
    /// Nil until the updater reports a status.
    public var phase: SettingsUpdatePhase? {
        guard let status, !status.isEmpty else { return nil }
        switch status {
        case "checking": return .checking
        case "upToDate": return .upToDate
        case "available": return .available
        case "downloading": return .downloading(progress: progress)
        case "installing": return .installing
        case "failed": return .failed
        default: return .notChecked
        }
    }

    private var replacing: Bool { status == "downloading" || status == "installing" }

    public var busy: Bool { replacing || status == "checking" }

    /// The version that can be installed now.
    public var installable: String? {
        guard let available, !available.isEmpty, !replacing else { return nil }
        return available
    }

    /// The replaced version that can be put back now.
    public var restorable: String? { replacing ? nil : previous }
}

public enum SettingsFnStatus: Sendable, Equatable {
    case running
    case needsAccessibility
    case needsInputMonitoring
    case failed(String?)
}

extension SettingsConveniences {
    public var fnState: SettingsFnStatus {
        switch fnStatus {
        case "running"?: return .running
        case "needsAccessibility"?: return .needsAccessibility
        case "needsInputMonitoring"?: return .needsInputMonitoring
        default: return .failed(fnDetail.flatMap { $0.isEmpty ? nil : $0 })
        }
    }

    /// Accessibility is granted and Input Monitoring is not, which key shortcuts may still need.
    public var mayNeedInputMonitoring: Bool { accessibility == true && inputMonitoring != true }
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

/// How current an account's reading is, when that is worth saying.
public enum SettingsReadingFreshness: Sendable, Equatable {
    /// The last read failed. `since` is the time of the last good one.
    case failed(since: Date?, reason: String)
    case aged(ElapsedStep)
}

/// The time until a usage window resets, in whole minutes and never less than one.
public struct SettingsTimeLeft: Sendable, Equatable {
    public let days: Int
    public let hours: Int
    public let minutes: Int

    /// Nil once the reset has passed.
    public init?(until seconds: Double, now: Date) {
        let left = seconds - now.timeIntervalSince1970
        if left <= 0 { return nil }
        let total = max(1, Int((left / 60).rounded()))
        days = total / 1440
        hours = (total % 1440) / 60
        minutes = total % 60
    }
}

extension SettingsClaudeAccount {
    public var seenSignedIn: Bool { active == true || capturedAt != nil }
}

extension SettingsAccount {
    public var hasSummary: Bool { !(summary ?? "").isEmpty }

    /// The summary, or how to sign in when there is none.
    public var summaryText: String { hasSummary ? summary ?? "" : signInExplanation ?? "" }

    /// The provider refused this computer's saved sign-in.
    public var accessRefused: Bool { refusedAccess == true }
    public var signInNeeded: Bool { needsRenewal == true }
    /// Signing in is offered while nothing has been read and the provider names a way to.
    public var offersSignIn: Bool { !hasSummary && signInTitle != nil }
    /// A keychain item that was refused can be asked for again.
    public var offersKeychainAccess: Bool { usesKeychain == true && accessRefused }
    public var offersForget: Bool { hasSummary }

    /// - Parameter quiet: An age up to this many seconds says nothing.
    public func freshness(now: Date, quiet: Double = 10 * 60) -> SettingsReadingFreshness? {
        if needsRenewal == true { return nil }
        let read = lastReadAt.flatMap(SettingsRules.parseISO)
        if let lastError, !lastError.isEmpty { return .failed(since: read, reason: lastError) }
        guard let read else { return nil }
        let elapsed = now.timeIntervalSince(read)
        return elapsed <= quiet ? nil : .aged(ElapsedStep(seconds: elapsed))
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

    /// Where a usage bar of an account row turns to warning and to problem, as fractions.
    public static let usageWarnFraction = 0.6
    public static let usageProblemFraction = 0.85

    /// How full a usage window reads. The thresholds are the host's, as fractions.
    public static func usageTone(_ fraction: Double, warn: Double, problem: Double) -> DisplayTone {
        if fraction >= problem { return .problem }
        if fraction >= warn { return .warning }
        return .ok
    }

    /// The accounts in provider order; unlisted providers follow in their given order.
    public static func ordered(_ accounts: [SettingsAccount], providerOrder: [String]) -> [SettingsAccount] {
        RightKitSavedOrder.arrange(accounts, by: providerOrder, id: \.id)
    }
}

/// What a nearby device proved about itself.
public enum SettingsDeviceProof: Sendable, Equatable {
    case key
    case address
    case none
}

extension SettingsTrustDevice {
    public var proofLevel: SettingsDeviceProof {
        proof == "certificate" ? .key : proof == "callback" ? .address : .none
    }

    /// The person's label, else the name the device gives itself.
    public var displayName: String? { [label, alias].compactMap { $0 }.first { !$0.isEmpty } }

    /// Allowed, yet unable to prove its identity.
    public var allowedUnverified: Bool { verified != true && state == "allow" }
}

public enum SettingsSharingStatus: Sendable, Equatable {
    case off
    case starting
    case failed(String)
    case visible(alias: String, devices: Int)

    /// Nil while sharing is on but neither running nor failed.
    public init?(enabled: Bool, share: SettingsShareState?) {
        guard enabled else { self = .off; return }
        guard let share else { self = .starting; return }
        if let error = share.error, !error.isEmpty {
            self = .failed(error)
        } else if share.running {
            self = .visible(alias: share.alias ?? "", devices: share.devices.count)
        } else {
            return nil
        }
    }
}

public enum SettingsChatLinkStatus: Sendable, Equatable {
    case offline(sinceMs: Double?, reason: String)
    case linked(chats: Int, lastOkMs: Double?)
}

extension SettingsChatLink {
    public var status: SettingsChatLinkStatus {
        if let error, !error.isEmpty { return .offline(sinceMs: lastErrorMs, reason: error) }
        return .linked(chats: chats ?? 0, lastOkMs: lastOkMs)
    }
}

extension SettingsChat {
    /// The failure that replaces the status line, whether or not sharing is on.
    public var failure: String? { lastError.flatMap { $0.isEmpty ? nil : $0 } }
}

extension SettingsChatRow {
    /// Only a chat on this computer has an inbox to look into.
    public var showsInbox: Bool { local == true && ((unread ?? 0) > 0 || (evicted ?? 0) > 0) }
}

/// The chats of one device, with the Codex ones cut to a limit.
public struct SettingsChatSection: Sendable, Equatable {
    public let device: String
    public let claude: [SettingsChatRow]
    public let codex: [SettingsChatRow]
    public let codexCount: Int
}

/// The orders and names of the nearby page.
public enum SettingsNearbyRules {
    /// The most Codex chats one computer's section lists.
    public static let codexListLimit = 8

    /// Present devices first, then the most recently seen.
    public static func trustedOrder(_ devices: [SettingsTrustDevice]) -> [SettingsTrustDevice] {
        devices.sorted { left, right in
            let leftPresent = left.present == true
            let rightPresent = right.present == true
            if leftPresent != rightPresent { return leftPresent }
            return (left.lastSeenMs ?? 0) > (right.lastSeenMs ?? 0)
        }
    }

    /// Whether the card of nearby devices shows: sharing runs, and the setting is on or not published.
    public static func showsDevices(enabled: SettingsJSON?, share: SettingsShareState?) -> Bool {
        (enabled == nil || enabled?.boolValue == true) && share?.running == true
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

    public static func sections(_ chats: [SettingsChatRow], codexLimit: Int = codexListLimit) -> [SettingsChatSection] {
        chatDevices(chats).map { device in
            let here = chats.filter { ($0.device ?? "") == device }
            let codex = here.filter { $0.kind == "codex" }
            return SettingsChatSection(
                device: device, claude: here.filter { $0.kind == "claude" },
                codex: Array(codex.prefix(codexLimit)), codexCount: codex.count)
        }
    }

    /// The time since a millisecond timestamp.
    public static func age(_ ms: Double, now: Date = Date()) -> ElapsedStep {
        ElapsedStep(seconds: now.timeIntervalSince1970 - ms / 1000)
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

    /// The cards a search shows: a pinned row always, a foot line only as an alert under a shown
    /// row, and no card without a row that matched. No words shows every card as it is.
    public static func shown(_ cards: [SettingsCardSpec], page: String, words: [String]) -> [SettingsCardSpec] {
        if words.isEmpty { return cards }
        return cards.compactMap { card in
            let rows = shownRows(card, page: page, words: words)
            guard rows.contains(where: { !$0.isFoot && !$0.isPinned }) else { return nil }
            return SettingsCardSpec(id: card.id, title: card.title, rows: rows)
        }
    }

    private static func shownRows(_ card: SettingsCardSpec, page: String, words: [String]) -> [SettingsRowSpec] {
        var kept: [SettingsRowSpec] = []
        var anchor = true
        for row in card.rows {
            if row.isFoot {
                if row.isAlert && anchor { kept.append(row) }
            } else {
                let shown = row.isPinned || matches("\(row.text) \(card.title) \(page)", words)
                anchor = shown
                if shown { kept.append(row) }
            }
        }
        return kept
    }
}

/// What a settings catalog is built from: what the notch publishes, over the host's defaults.
public struct SettingsCatalogContext: Sendable, Equatable {
    public var windows = false
    public var options: [String: [String]]
    public var displays: [SettingsDisplay] = []
    public var hasToolWheel = true

    /// - Parameter toolWheelKey: a notch that reports settings without this key has no tool wheel.
    public init(state: SettingsNotchState?, defaults: [String: [String]], toolWheelKey: String) {
        options = defaults
        guard let state else { return }
        windows = state.isWindows
        options = state.options(over: defaults)
        displays = state.displays
        hasToolWheel = state.settings[toolWheelKey] != nil
    }

    /// The choices of a setting. The display setting offers `follow` and then each display;
    /// any other offers its options, worded by `label`.
    public func choices(
        _ key: String, displayKey: String, follow: HubChoice, label: (String) -> String
    ) -> [HubChoice] {
        if key == displayKey { return [follow] + displays.map { HubChoice(value: $0.id, title: $0.name) } }
        return (options[key] ?? []).map { HubChoice(value: $0, title: label($0)) }
    }
}
