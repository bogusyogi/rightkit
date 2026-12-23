#if os(macOS)
import UserNotifications

extension RightKitPermissionProbes {
    public static func notifications() async -> RightKitPermissionStatus {
        await withCheckedContinuation { done in
            UNUserNotificationCenter.current().getNotificationSettings { settings in
                switch settings.authorizationStatus {
                case .authorized, .provisional: done.resume(returning: .granted)
                case .denied: done.resume(returning: .needsApproval)
                case .notDetermined: done.resume(returning: .off)
                default: done.resume(returning: .unknown)
                }
            }
        }
    }
}
#endif
