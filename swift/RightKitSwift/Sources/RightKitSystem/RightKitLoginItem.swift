#if os(macOS)
import AppKit
import Foundation
import ServiceManagement

/// The running app as a login item (`SMAppService.mainApp`).
public enum RightKitLoginItem {
    public static var status: RightKitPermissionStatus {
        switch SMAppService.mainApp.status {
        case .enabled: return .granted
        case .requiresApproval: return .needsApproval
        case .notRegistered: return .off
        case .notFound: return .unknown
        @unknown default: return .unknown
        }
    }

    public static var isEnabled: Bool { status == .granted }

    public static func register() throws { try SMAppService.mainApp.register() }

    public static func unregister() throws { try SMAppService.mainApp.unregister() }
}

extension RightKitPermissionProbes {
    /// Asks for consent to automate `bundleIdentifier`, launching it in the background first when it
    /// is not running. Throws when it cannot be launched.
    @MainActor
    public static func requestAutomation(bundleIdentifier: String) async throws -> RightKitPermissionStatus {
        if NSRunningApplication.runningApplications(withBundleIdentifier: bundleIdentifier).isEmpty,
           let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier) {
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = false
            _ = try await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        }
        return await Task.detached(priority: .userInitiated) {
            automation(bundleIdentifier: bundleIdentifier, ask: true)
        }.value
    }
}
#endif
