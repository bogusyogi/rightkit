#if os(macOS)
import AppKit

public enum RightKitScreenLock {
    private static let loginFramework =
        "/System/Library/PrivateFrameworks/login.framework/Versions/Current/login"

    typealias LockCall = @convention(c) () -> Int32

    /// The system's own "lock now" call; nil when this macOS does not offer it.
    static func lockCall() -> LockCall? {
        guard let handle = dlopen(loginFramework, RTLD_LAZY),
              let symbol = dlsym(handle, "SACLockScreenImmediate")
        else { return nil }
        return unsafeBitCast(symbol, to: LockCall.self)
    }

    /// Locks the screen. False when this Mac has no lock call.
    @discardableResult
    public static func lock() -> Bool {
        guard let call = lockCall() else { return false }
        // The call's result is not documented, so it is not read.
        _ = call()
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
