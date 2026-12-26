#if !os(watchOS)
// The push wake host of a device whose computers are its saved pairings.
#if os(iOS)
import RightKitAgentClient

extension PushWakeCoordinator.Host {
    public static func device(
        isOn: @escaping @MainActor () -> Bool,
        becomeDelegate: @escaping @MainActor () -> Void,
        pairings: any DaemonPersisting,
        environment: String,
        fallbackBundleID: String,
        registrationFailed: @escaping @MainActor () -> Void
    ) -> PushWakeCoordinator.Host {
        device(
            isOn: isOn,
            becomeDelegate: becomeDelegate,
            computers: { pairings.wakeComputers() },
            activeBase: { pairings.wakeActiveBase() },
            environment: environment,
            fallbackBundleID: fallbackBundleID,
            registrationFailed: registrationFailed
        )
    }
}
#endif
#endif
