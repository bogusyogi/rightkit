// Device-authentication gate with a grace window. The host names the preference key.
#if !os(watchOS)
import Foundation
import LocalAuthentication
import Observation

@MainActor
@Observable
public final class AppLockGate {
    private let requireBiometricsKey: String

    public var requireBiometrics: Bool {
        didSet {
            UserDefaults.standard.set(requireBiometrics, forKey: requireBiometricsKey)
            if !requireBiometrics { lastUnlockedAt = nil }
        }
    }

    public var graceInterval: TimeInterval = 5 * 60

    private var lastUnlockedAt: Date?
    @ObservationIgnored private var backgroundedAt: Date?

    public init(requireBiometricsKey: String, defaults: UserDefaults = .standard) {
        self.requireBiometricsKey = requireBiometricsKey
        self.requireBiometrics = defaults.object(forKey: requireBiometricsKey) == nil
            ? true
            : defaults.bool(forKey: requireBiometricsKey)
    }

    public var isCurrentlyUnlocked: Bool {
        guard requireBiometrics else { return true }
        guard let lastUnlockedAt else { return false }
        return Date().timeIntervalSince(lastUnlockedAt) < graceInterval
    }

    public func unlockIfNeeded(reason: String) async throws {
        guard requireBiometrics else { return }
        if isCurrentlyUnlocked { return }

        let context = LAContext()
        context.localizedReason = reason

        let success: Bool
        do {
            success = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        } catch let error as LAError {
            switch error.code {
            case .userCancel, .userFallback, .systemCancel, .appCancel:
                throw SecretStore.Failure.notAuthenticated
            case .biometryLockout:
                throw SecretStore.Failure.biometryLockedOut
            case .passcodeNotSet, .biometryNotAvailable, .biometryNotEnrolled:
                throw SecretStore.Failure.deviceNotSecured
            default:
                throw SecretStore.Failure.notAuthenticated
            }
        }
        guard success else { throw SecretStore.Failure.notAuthenticated }
        lastUnlockedAt = Date()
    }

    public func didEnterBackground(at date: Date = Date()) {
        backgroundedAt = date
    }

    /// Applies `lockIfStale` to the time spent in the background, once.
    public func didBecomeActive() {
        if let backgroundedAt { lockIfStale(backgroundedAt: backgroundedAt) }
        backgroundedAt = nil
    }

    public func lockIfStale(backgroundedAt: Date) {
        guard requireBiometrics, let lastUnlockedAt else { return }
        if backgroundedAt.timeIntervalSince(lastUnlockedAt) >= graceInterval {
            self.lastUnlockedAt = nil
        }
    }
}
#endif
