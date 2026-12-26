import Foundation
import RightKitPresentation

// What each settings row may show or do, as typed values. Wording, tone and layout stay in the app.

/// What one usage window of an account row reads.
public enum SettingsWindowReading: Equatable, Sendable {
    /// The window has not reset: the time left and the used share, held to 0...1.
    case live(left: SettingsTimeLeft, used: Double)
    /// The reset time has passed, so the figure read before it no longer counts.
    case reset
    /// Nothing was read for this window.
    case unread

    public init(_ window: SettingsClaudeWindow?, now: Date) {
        guard let window else {
            self = .unread
            return
        }
        guard let left = SettingsTimeLeft(until: window.resetsAt, now: now) else {
            self = .reset
            return
        }
        self = .live(left: left, used: ValueFormat.clamped(window.usedFraction))
    }
}

extension SettingsGauges {
    /// Whether a step of `offset` from `index` stays on a list of `count` rows.
    public static func canMove(at index: Int, by offset: Int, count: Int) -> Bool {
        let target = index + offset
        return target >= 0 && target < count
    }
}

extension SettingsAccount {
    /// The text a settings search reads for an account. The host words the freshness.
    public func searchText(freshness: String) -> String {
        let listed = (claudeAccounts ?? []).map { "\($0.name) \($0.email ?? "") \($0.plan ?? "")" }.joined(separator: " ")
        return "\(name) \(summaryText) \(freshness) \(listed)"
    }
}

extension SettingsClaudeAccount {
    public var isActive: Bool { active == true }

    /// When the shown figures were saved, for an account that is not the active one.
    public var cachedAt: Double? { isActive ? nil : capturedAt }

    /// An account can be forgotten once it is inactive and its folder is gone.
    public var canForget: Bool { !isActive && onDisk == false }
}

extension SettingsClaudeScan.Root {
    public func isSignedIn(_ account: SettingsClaudeScan.Account) -> Bool { account.account == signedIn }
}

extension SettingsClaudeElsewhere.Account {
    /// The account's limits on one line, with the reading's age in whole minutes.
    public func line(noReading: String, age: (_ minutes: Int) -> String) -> String {
        ValueFormat.limitsLine(
            label, limits: limits.map { (name: $0.label, usedPercent: $0.usedPercent) }, noReading: noReading,
            ageSuffix: ageMinutes.map(age))
    }
}

/// Whether a setting the notch may not know yet can be shown.
public enum SettingsKeyGate: Sendable, Equatable {
    case published
    /// The notch reported its settings and this key is not among them.
    case unpublished
    /// The notch has not reported yet.
    case unknown

    public init(published: Bool, reported: Bool) {
        self = published ? .published : reported ? .unpublished : .unknown
    }
}

extension SettingsNotchPageModel {
    public func gate(_ key: String) -> SettingsKeyGate {
        SettingsKeyGate(published: has(key), reported: state != nil)
    }

    /// Whether the notch publishes `key` with what its row needs.
    public func publishes(_ key: String, _ need: SettingsRowNeed) -> Bool {
        switch need {
        case .value: return has(key)
        case .options: return !options(key).isEmpty
        case .number: return number(key) != nil
        }
    }
}

extension SettingsHubProcess {
    /// Only a latched process waits to be retried; the others come back on their own.
    public var canRetry: Bool {
        if case .latched = self { return true }
        return false
    }
}

/// What the chat group of the nearby page shows below its switches.
public struct SettingsChatOverview: Sendable, Equatable {
    public enum Status: Sendable, Equatable {
        /// The failure replaces the status line, whether or not chat is on.
        case failed(String)
        case off
        case on(localChats: Int, links: [SettingsChatLink])
    }

    public struct Sent: Sendable, Equatable {
        public let ms: Double
        /// Nil when the hub did not say how the last message ended.
        public let outcome: String?
    }

    public let status: Status
    public let lastSent: Sent?
    public let chats: [SettingsChatRow]

    public init(_ chat: SettingsChat?) {
        let enabled = SettingsChatOption.enabled.isOn(chat)
        if let failure = chat?.failure {
            status = .failed(failure)
        } else if !enabled {
            status = .off
        } else {
            status = .on(localChats: chat?.localChats ?? 0, links: chat?.links ?? [])
        }
        let activity = enabled ? chat?.activity : nil
        lastSent = activity.flatMap { activity in activity.sentMs.map { Sent(ms: $0, outcome: activity.lastOutcome) } }
        chats = enabled ? chat?.chats ?? [] : []
    }
}

extension SettingsTrustDevice {
    /// A device that is nearby now would only be listed again at once.
    public var canForget: Bool { present != true }
}

extension SettingsPermissionsModel {
    /// A scan ran and found no grant left behind.
    public var foundNothing: Bool { stale?.isEmpty == true }

    public var canClear: Bool { !(busy || picked.isEmpty) }
}

extension SettingsRules {
    /// What saving a typed whole number does: the text the field then holds and the value to write. Text
    /// that is not a number goes back to the published value, and nothing is written for no change.
    public static func wholeCommit(
        _ draft: String, published: Double, min: Int, max: Int
    ) -> (text: String, write: Double?) {
        let next = typedWhole(draft, min: min, max: max) ?? published
        return (SettingsFormat.number(next), next != published ? next : nil)
    }
}

/// The text of a shortcut being typed, and whether the last save refused it.
public struct SettingsShortcutDraft: Sendable, Equatable {
    public var text = ""
    public private(set) var invalid = false

    public init() {}

    public mutating func begin(_ stored: String) {
        text = stored
        invalid = false
    }

    public mutating func cancel() { invalid = false }

    /// The shortcut to store, or nil when the text is not one.
    public mutating func save(optionName: String, allowCommand: Bool) -> String? {
        let value = SettingsRules.normalizeShortcut(text, optionName: optionName, allowCommand: allowCommand)
        invalid = value == nil
        return value
    }
}

extension SecureBoxModel {
    /// Saves the number typed in a row, held to its limits. Text that is not a number drops the row's draft
    /// before this returns, and nothing is sent. A number drops it once the value is accepted; a refused or
    /// unconfirmed value keeps it. Returns the save that was started.
    @discardableResult
    public func saveNumber(
        _ key: String, text: String, limits: ClosedRange<Int>, label: String? = nil,
        dropDraft: @escaping @MainActor () -> Void
    ) -> Task<Void, Never>? {
        guard let next = SettingsRules.typedWhole(text, min: limits.lowerBound, max: limits.upperBound) else {
            dropDraft()
            return nil
        }
        return Task {
            if await saved(key, .number(next), label: label) { dropDraft() }
        }
    }
}
