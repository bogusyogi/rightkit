#if canImport(LocalAuthentication) && canImport(Observation)
import Foundation
import Observation

/// The words an app lock shows.
public struct DeviceAppLockWording: Sendable {
    public let unlockReason: String
    public let unavailable: String
    public let couldNotVerify: String

    public init(unlockReason: String, unavailable: String, couldNotVerify: String) {
        self.unlockReason = unlockReason
        self.unavailable = unavailable
        self.couldNotVerify = couldNotVerify
    }
}

/// An ``AppLockCoordinator`` with its setting stored in the standard defaults under `defaultsKey`,
/// on unless the owner turned it off. A passcode that vanishes mid-check never passes.
@MainActor @Observable
public final class DeviceAppLock {
    private let coordinator: AppLockCoordinator
    private let defaultsKey: String
    private let wording: DeviceAppLockWording

    public init(defaultsKey: String, graceSeconds: TimeInterval, wording: DeviceAppLockWording) {
        self.defaultsKey = defaultsKey
        self.wording = wording
        coordinator = AppLockCoordinator(
            isEnabled: Self.isOn(defaultsKey), graceSeconds: graceSeconds, unlockReason: wording.unlockReason,
            authenticator: SystemOwnerAuthentication(passesWhenPasscodeVanishes: false))
    }

    private static func isOn(_ key: String) -> Bool {
        UserDefaults.standard.object(forKey: key) as? Bool ?? true
    }

    public var locked: Bool { coordinator.isLocked }
    public var asking: Bool { coordinator.isAsking }

    /// Whether the content is hidden from the app switcher: the lock is on, the scene is not active and
    /// the system prompt is not what made it so.
    public func covers(sceneActive: Bool) -> Bool {
        Self.isOn(defaultsKey) && !asking && !sceneActive
    }

    public var failure: String? {
        switch coordinator.failure {
        case .unavailable: return wording.unavailable
        case .couldNotVerify: return wording.couldNotVerify
        case nil: return nil
        }
    }

    public var methodName: String { SystemOwnerAuthentication.biometryKind.systemName }
    public var methodSymbolName: String { SystemOwnerAuthentication.biometryKind.symbolName }

    public func didEnterBackground() {
        coordinator.didEnterBackground()
    }

    @discardableResult
    public func didBecomeActive() -> Bool {
        coordinator.didBecomeActive()
    }

    public func unlock() async {
        await coordinator.unlock()
    }

    public func confirmOwner(reason: String) async -> Bool {
        await coordinator.confirmOwner(reason: reason)
    }

    public func approve(reason: String) async -> Bool {
        await coordinator.approve(reason: reason)
    }

    public func setEnabled(_ on: Bool) {
        UserDefaults.standard.set(on, forKey: defaultsKey)
        coordinator.setEnabled(on)
    }
}
#endif
