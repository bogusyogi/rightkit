#if os(macOS)
import AppKit

public enum RightKitScreenLock {
    private static let sessionTool =
        "/System/Library/CoreServices/Menu Extras/User.menu/Contents/Resources/CGSession"

    /// Locks the screen. False when this Mac has no lock helper.
    @discardableResult
    public static func lock() -> Bool {
        guard FileManager.default.isExecutableFile(atPath: sessionTool) else { return false }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: sessionTool)
        process.arguments = ["-suspend"]
        try? process.run()
        return true
    }
}

extension RightKitProcesses {
    /// The name a person knows an app by, or the bundle identifier when it cannot be found.
    public static func displayName(bundleIdentifier: String) -> String {
        if let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundleIdentifier).first,
           let name = app.localizedName { return name }
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleIdentifier) {
            return FileManager.default.displayName(atPath: url.path)
                .replacingOccurrences(of: ".app", with: "")
        }
        return bundleIdentifier
    }
}
#endif
