import Foundation
import RightKitCredentials

/// Device-only Keychain persistence for license housekeeping (``LicenseDeviceStateStoring``), so
/// queued activation tokens and lease identities never sit in `UserDefaults`. Items are
/// `afterFirstUnlockThisDeviceOnly` generic passwords: service = `namespace`, account = key.
/// Failures read as absent and drop writes, like any best-effort device preference.
public struct KeychainLicenseDeviceState: LicenseDeviceStateStoring {
    public let namespace: String

    public init(namespace: String) { self.namespace = namespace }

    private func store() -> SecretsStore? {
        try? SecretsStore(namespace: namespace, accessibility: .afterFirstUnlockThisDeviceOnly)
    }

    public func data(forKey key: String) -> Data? {
        try? store()?.get(key)
    }

    public func set(_ data: Data?, forKey key: String) {
        if let data {
            _ = try? store()?.set(key, data)
        } else {
            _ = try? store()?.delete(key)
        }
    }
}

/// One `UserDefaults` boolean as device state, for a flag an app already persists under its own key
/// (for example a ``BridgeConsumptionGate`` flag). Every requested key maps to `flagKey`: any
/// non-nil value stores `true`, nil removes it.
public final class UserDefaultsFlagLicenseDeviceState: LicenseDeviceStateStoring, @unchecked Sendable {
    private let defaults: UserDefaults
    private let flagKey: String

    public init(flagKey: String, defaults: UserDefaults = .standard) {
        self.flagKey = flagKey
        self.defaults = defaults
    }

    public func data(forKey key: String) -> Data? { defaults.bool(forKey: flagKey) ? Data([1]) : nil }

    public func set(_ data: Data?, forKey key: String) {
        if data == nil { defaults.removeObject(forKey: flagKey) } else { defaults.set(true, forKey: flagKey) }
    }
}

public extension LegacyLicenseRemovalMigration {
    /// ``adopt(into:defaults:activationTokenKey:leaseRemovalsKey:)`` for a controller that kept its
    /// owed removals in device state (a UTF-8 activation token, a JSON array of lease rows). The
    /// legacy values are deleted only after the queue reported success.
    @discardableResult
    static func adopt(
        into queue: PendingLicenseRemovalQueue, from legacy: any LicenseDeviceStateStoring,
        activationTokenKey: String, leaseRemovalsKey: String
    ) async -> Int? {
        let leaseData = legacy.data(forKey: leaseRemovalsKey)
        let token = legacy.data(forKey: activationTokenKey).flatMap { String(data: $0, encoding: .utf8) }
        guard leaseData != nil || token != nil else { return 0 }
        guard let added = await queue.adoptLegacy(leaseRemovalsJSON: leaseData, activationTokens: token.map { [$0] } ?? []) else { return nil }
        if leaseData != nil { legacy.set(nil, forKey: leaseRemovalsKey) }
        if token != nil { legacy.set(nil, forKey: activationTokenKey) }
        return added
    }
}
