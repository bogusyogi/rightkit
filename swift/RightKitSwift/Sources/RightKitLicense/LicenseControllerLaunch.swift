import Foundation

extension LicenseClientConfiguration {
    /// The `appVersion` of a bundle: its marketing version, else its build number, else `fallback`.
    public static func bundleVersion(_ bundle: Bundle = .main, fallback: String = "0.0.0") -> String {
        (bundle.infoDictionary?["CFBundleShortVersionString"] as? String)
            ?? (bundle.infoDictionary?["CFBundleVersion"] as? String)
            ?? fallback
    }
}

#if canImport(Combine)
extension LicenseController {
    /// Moves the removals an earlier controller kept in `legacy` device state into the durable queue,
    /// then delivers what is owed. The legacy values are deleted only once the queue holds them.
    public func retryPendingRemovals(
        adopting legacy: any LicenseDeviceStateStoring, activationTokenKey: String, leaseRemovalsKey: String
    ) async {
        if let queue = pendingRemovals {
            await LegacyLicenseRemovalMigration.adopt(
                into: queue, from: legacy,
                activationTokenKey: activationTokenKey, leaseRemovalsKey: leaseRemovalsKey)
        }
        await retryPendingRemovals()
    }

    /// The licence work of a launch: the removals still owed, including ones an earlier controller
    /// kept, go out first; then the record is refreshed without touching `message`.
    public func resumeAtLaunch(
        adopting legacy: any LicenseDeviceStateStoring, activationTokenKey: String, leaseRemovalsKey: String
    ) async {
        await retryPendingRemovals(
            adopting: legacy, activationTokenKey: activationTokenKey, leaseRemovalsKey: leaseRemovalsKey)
        await refresh(silent: true)
    }
}
#endif
