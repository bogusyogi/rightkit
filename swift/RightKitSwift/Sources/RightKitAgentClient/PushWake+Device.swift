#if !os(watchOS)
// The push wake host of a phone or tablet, and the routing of a remote notification.
#if os(iOS)
import Foundation
import RightKitCloudSync
import UIKit
import UserNotifications

extension PushWakeCoordinator.Host {
    /// Registers with the system for alerts and remote notifications and opens routes in this app.
    public static func device(
        isOn: @escaping @MainActor () -> Bool,
        becomeDelegate: @escaping @MainActor () -> Void,
        computers: @escaping @MainActor () -> [DaemonConfig],
        activeBase: @escaping @MainActor () -> String?,
        environment: String,
        fallbackBundleID: String,
        registrationFailed: @escaping @MainActor () -> Void
    ) -> PushWakeCoordinator.Host {
        PushWakeCoordinator.Host(
            isOn: isOn,
            becomeDelegate: becomeDelegate,
            register: {
                _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])
                UIApplication.shared.registerForRemoteNotifications()
            },
            open: { _ = await UIApplication.shared.open($0) },
            computers: computers,
            activeBase: activeBase,
            environment: environment,
            bundleID: { Bundle.main.bundleIdentifier ?? fallbackBundleID },
            registrationFailed: registrationFailed
        )
    }
}

extension PushWakeCoordinator {
    /// A wake push needs no fetch; every other push goes to template sync, which answers it.
    public func receiveRemoteNotification(
        _ userInfo: [AnyHashable: Any],
        templates: PromptTemplateSyncHost,
        completion: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        if ownsWake(userInfo) {
            completion(.noData)
            return
        }
        Task { @MainActor in
            completion(await templates.handlePush(userInfo: userInfo).fetchResult)
        }
    }
}
#endif
#endif
