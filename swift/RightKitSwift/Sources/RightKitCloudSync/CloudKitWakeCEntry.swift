#if os(macOS) && canImport(CloudKit) && canImport(AppKit)
import Foundation

/// The thread handling behind C entry points for a ``CloudKitWakeHost``: callable from any thread,
/// with the host made on the main thread when first needed. The exported symbol names stay the
/// app's; each calls one method.
public final class CloudKitWakeCEntry: Sendable {
    public typealias Callback = @Sendable @convention(c) (Int32) -> Void

    private let configuration: CloudKitWakeHost.Configuration
    @MainActor private var instance: CloudKitWakeHost?

    public init(configuration: CloudKitWakeHost.Configuration) {
        self.configuration = configuration
    }

    @MainActor private var host: CloudKitWakeHost {
        if let instance { return instance }
        let created = CloudKitWakeHost(configuration: configuration)
        instance = created
        return created
    }

    /// The callback receives ``CloudKitWakeReason`` raw values; nil removes it. On the main thread
    /// it takes effect before this returns.
    public func setObserver(_ callback: Callback?) {
        let observer = Self.observer(for: callback)
        let install: @MainActor @Sendable () -> Void = { self.host.setObserver(observer) }
        if Thread.isMainThread {
            MainActor.assumeIsolated(install)
        } else {
            DispatchQueue.main.async { MainActor.assumeIsolated(install) }
        }
    }

    /// Non-zero enables.
    public func setEnabled(_ enabled: Int32) {
        DispatchQueue.main.async { MainActor.assumeIsolated { self.host.setEnabled(enabled != 0) } }
    }

    public func invalidateSubscription() {
        DispatchQueue.main.async { MainActor.assumeIsolated { self.host.invalidateSubscription() } }
    }

    static func observer(for callback: Callback?) -> CloudKitWakeHost.Observer? {
        guard let callback else { return nil }
        return { reason in callback(reason.rawValue) }
    }
}
#endif
