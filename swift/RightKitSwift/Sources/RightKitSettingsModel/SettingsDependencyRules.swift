import Foundation

/// The chat switches of the shared chat state, with what each reads before the hub has said.
public enum SettingsChatOption: CaseIterable, Sendable {
    case enabled
    case claudeHookDelivery
    case terminalChats
    case claudeProfiles
    case muse
    case stampUserWords
    case codexWakeIdle
    case claudeWakeIdle
    case museWakeIdle
    case receiptNotices
    case socketFallback

    /// What a new install has.
    public var onByDefault: Bool { self != .claudeHookDelivery }

    /// Whether the switch reads on; a state that leaves it out is off for delivery and receipts, on for the rest.
    public func isOn(_ chat: SettingsChat?) -> Bool {
        published(chat) ?? (self != .claudeHookDelivery && self != .receiptNotices)
    }

    private func published(_ chat: SettingsChat?) -> Bool? {
        switch self {
        case .enabled: return chat?.enabled
        case .claudeHookDelivery: return chat?.claudeHookDelivery
        case .terminalChats: return chat?.terminalChats
        case .claudeProfiles: return chat?.chatClaudeProfiles
        case .muse: return chat?.chatMuse
        case .stampUserWords: return chat?.stampUserWords
        case .codexWakeIdle: return chat?.codexWakeIdle
        case .claudeWakeIdle: return chat?.claudeWakeIdle
        case .museWakeIdle: return chat?.museWakeIdle
        case .receiptNotices: return chat?.chatReceiptNotices
        case .socketFallback: return chat?.chatSocketFallback
        }
    }
}

/// Which switch each owner-only setting hangs on: it cannot be changed while that switch is off.
public enum SettingsSecureRules {
    public static let toolsKey = "remoteTools"
    public static let loginsKey = "remoteFormFillLogins"
    public static let managersKey = "remoteFormFillLoginManagers"
    /// Settings that hang on no switch.
    public static let freeKeys: Set<String> = ["ownerCheck"]

    /// The switch `key` needs on, or nil when it needs none. The login managers need saved logins; the rest need
    /// remote tools.
    public static func requiredSwitch(for key: String) -> String? {
        if freeKeys.contains(key) { return nil }
        return key == managersKey ? loginsKey : toolsKey
    }

    public static func blocked(_ key: String, isOn: (String) -> Bool) -> Bool {
        requiredSwitch(for: key).map { !isOn($0) } ?? false
    }
}

extension SettingsNotchPageModel {
    /// Whether the switch this owner-only setting hangs on is off.
    public func blocked(_ key: String) -> Bool { SettingsSecureRules.blocked(key) { bool($0) } }
}
