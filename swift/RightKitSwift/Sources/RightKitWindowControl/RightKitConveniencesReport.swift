#if os(macOS)
import CoreGraphics
import Foundation
import RightKitAccessibility
import RightKitHotkeys
import RightKitSystem

/// The conveniences of a host as it publishes them to other processes.
public enum RightKitConveniencesReport {
    @MainActor
    public static func snapshot(
        autoQuitApps: [String], isWanted: Bool, isActive: Bool, fn: RightKitFnCommandTap.Status,
        windowManagement: Any, settingsHotkey: Any
    ) -> [String: Any] {
        let own = [Bundle.main.bundleIdentifier, "com.apple.finder"].compactMap { $0 }
        let running = RightKitProcesses.choosableApps(excluding: Set(own)).map { ["id": $0.id, "name": $0.name] }
        let listed = autoQuitApps.map { id -> [String: String] in
            ["id": id, "name": RightKitProcesses.displayName(bundleIdentifier: id)]
        }
        let key = fn.published
        return [
            "accessibility": RightKitAXTrust.isTrusted(),
            "inputMonitoring": CGPreflightListenEventAccess(),
            "wanted": isWanted,
            "fnStatus": key.state,
            "fnDetail": key.detail,
            "active": isActive,
            "runningApps": running,
            "autoQuitApps": listed,
            "cutPasteResults": [] as [[String: Any]],
            "windowManagement": windowManagement,
            "settingsHotkey": settingsHotkey,
        ]
    }
}
#endif
