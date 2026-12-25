#if os(macOS)
import Foundation
import RightKitSystem

/// A spoken-dictation note a Hub asks the notch to post.
public enum HostVoiceNotice: String, Sendable {
    case gettingReady, failed, clipboardRecovery, cancelSaved, screenshotTaken
}

/// One thing a Hub command asks the host to do.
public enum HostNotchEffect: Equatable, Sendable {
    case signIn(provider: String)
    case signOut(provider: String)
    case allowAccess(provider: String)
    case renameClaudeAccount(id: String, name: String)
    case forgetClaudeAccount(id: String)
    case clearClipboard
    case refresh
    case resetPosition
    /// Nil for a note this build does not know; the command is then refused.
    case voiceNotice(HostVoiceNotice?)
    case previewResetAlert
    case previewSessionLimitAlert
    case previewWeeklyLimitAlert
    case sendTestNotification
    case requestPermission(id: String)
    /// The helper's grant, which the host then watches.
    case requestHelperPermission
    case enableHelper
    case disableHelper
    case openLoginItems
    case restartMembrane
    case retryHub
    case restartEngine
    case checkForUpdates
    case installUpdate
    case restorePrevious
    case driveAlert(id: String, message: String)
    case openSection(String)
}

/// The settings and effects behind the commands a Hub sends the process that owns the notch.
@MainActor
public protocol HostNotchCommandTarget: AnyObject {
    var gaugeIDs: [String] { get }
    /// Settings under this prefix name one window shortcut.
    var shortcutSettingPrefix: String { get }
    /// The sections `openSection` may name.
    var knownSections: Set<String> { get }
    func isConnected(_ id: String) -> Bool
    func setConnected(_ on: Bool, for id: String)
    func setProviderOrder(_ ids: [String])
    func setKeychainFallbackAgreed(_ on: Bool)
    /// A `set` arrived; nothing is written yet.
    func settingRequested(_ key: String, value: Any?)
    /// Nil when there is no such setting, else whether it now holds the value.
    func writeSetting(_ key: String, _ value: Any?) -> Bool?
    /// Writes one window shortcut and answers what is held now.
    func writeShortcut(_ shortcut: String, for id: String) -> String
    func perform(_ effect: HostNotchEffect)
    /// A command changed something that is now saved.
    func settingsChanged(_ key: String)
}

/// Decodes a Hub command, applies it to the target and answers `{"status": …}`, with a `reason` when
/// it was not done.
public enum HostNotchCommands {
    @MainActor
    public static func apply(_ command: [String: Any], to target: any HostNotchCommandTarget,
                             defaults: UserDefaults = .standard) -> [String: String] {
        let invalid = ["status": "rejected", "reason": "invalid"]
        let provider = command["provider"] as? String
        let name = command["command"] as? String
        var result = ["set", "connect", "order"].contains(name ?? "") ? invalid : ["status": "applied"]
        func committed() -> [String: String] {
            defaults.synchronize()
                ? ["status": "committed"]
                : ["status": "not_saved", "reason": "defaults_sync_failed"]
        }
        switch name {
        case "set":
            guard let key = command["key"] as? String else { return invalid }
            target.settingRequested(key, value: command["value"])
            if key.hasPrefix(target.shortcutSettingPrefix) {
                guard let shortcut = command["value"] as? String else { return invalid }
                let id = String(key.dropFirst(target.shortcutSettingPrefix.count))
                result = target.writeShortcut(shortcut, for: id) == shortcut ? committed() : invalid
            } else if let kept = target.writeSetting(key, command["value"]) {
                result = kept ? committed() : invalid
            } else {
                return invalid
            }
        case "connect":
            if let provider, let on = command["value"] as? Bool {
                if RightKitSettingChange.turnsOffLast(
                    provider, on: on, all: target.gaugeIDs, isOn: { target.isConnected($0) }) {
                    result = ["status": "rejected", "reason": "last_gauge"]
                    break
                }
                target.setConnected(on, for: provider)
                result = target.isConnected(provider) == on ? committed() : invalid
            }
        case "order":
            if let ids = command["value"] as? [String] {
                target.setProviderOrder(ids)
                result = committed()
            }
        case "signIn":
            if let provider { target.perform(.signIn(provider: provider)) }
        case "signOut":
            if let provider { target.perform(.signOut(provider: provider)) }
        case "allowAccess":
            if let provider { target.perform(.allowAccess(provider: provider)) }
        case "keychainFallback":
            if let on = command["value"] as? Bool {
                target.setKeychainFallbackAgreed(on)
                result = committed()
            }
        case "renameClaudeAccount":
            if let id = command["id"] as? String, let newName = command["name"] as? String {
                target.perform(.renameClaudeAccount(id: id, name: newName))
            }
        case "forgetClaudeAccount":
            if let id = command["id"] as? String { target.perform(.forgetClaudeAccount(id: id)) }
        case "clipboardClear": target.perform(.clearClipboard)
        case "refresh": target.perform(.refresh)
        case "resetPosition": target.perform(.resetPosition)
        case "voiceNotice":
            let notice = (command["key"] as? String).flatMap(HostVoiceNotice.init(rawValue:))
            target.perform(.voiceNotice(notice))
            if notice == nil { result = invalid }
        case "previewResetAlert": target.perform(.previewResetAlert)
        case "previewSessionLimitAlert": target.perform(.previewSessionLimitAlert)
        case "previewWeeklyLimitAlert": target.perform(.previewWeeklyLimitAlert)
        case "sendTestNotification": target.perform(.sendTestNotification)
        case "openAccessibilitySettings": target.perform(.requestPermission(id: "accessibility"))
        case "permissionRequest":
            if let id = command["id"] as? String {
                target.perform(id == "helper" ? .requestHelperPermission : .requestPermission(id: id))
            }
        case "helperEnable": target.perform(.enableHelper)
        case "helperDisable": target.perform(.disableHelper)
        case "openLoginItems": target.perform(.openLoginItems)
        case "membraneRetry": target.perform(.restartMembrane)
        case "hubRetry": target.perform(.retryHub)
        case "engineRestart": target.perform(.restartEngine)
        case "checkUpdates": target.perform(.checkForUpdates)
        case "installUpdate": target.perform(.installUpdate)
        case "restorePrevious": target.perform(.restorePrevious)
        case "driveAlert":
            if let id = command["id"] as? String, let message = command["message"] as? String {
                target.perform(.driveAlert(id: id, message: message))
            }
        case "openSection":
            if let section = command["key"] as? String, target.knownSections.contains(section) {
                target.perform(.openSection(section))
            }
        default: result = ["status": "rejected", "reason": "unsupported"]
        }
        if result["status"] == "committed", let name {
            let changed = ["connect": "connectedProviders", "order": "providerOrder"][name]
                ?? command["key"] as? String ?? name
            target.settingsChanged(changed)
        }
        return result
    }
}
#endif
