#if os(iOS)
import RightKitSpeech
import UIKit

/// `UIApplication` behind the calls that need it. Built in Swift 5 mode, so the background-task
/// closures call it from whatever thread they run on, as the hosts this replaces did.
extension BackgroundTaskKeeper {
    @available(iOSApplicationExtension, unavailable)
    public static func application(logName: String) -> BackgroundTaskKeeper {
        BackgroundTaskKeeper(
            invalidIdentifier: UIBackgroundTaskIdentifier.invalid.rawValue,
            logName: logName,
            begin: { name, expiration in
                UIApplication.shared.beginBackgroundTask(withName: name) { expiration() }.rawValue
            },
            end: { UIApplication.shared.endBackgroundTask(UIBackgroundTaskIdentifier(rawValue: $0)) }
        )
    }
}

@available(iOSApplicationExtension, unavailable)
public enum ScreenAwake {
    /// Keeps the screen on while `work` runs, then lets it sleep again.
    @MainActor
    public static func during(_ work: @MainActor () async -> Void) async {
        UIApplication.shared.isIdleTimerDisabled = true
        defer { UIApplication.shared.isIdleTimerDisabled = false }
        await work()
    }
}

@available(iOSApplicationExtension, unavailable)
public enum ProtectedData {
    public static var isAvailable: Bool { UIApplication.shared.isProtectedDataAvailable }
}
#endif
